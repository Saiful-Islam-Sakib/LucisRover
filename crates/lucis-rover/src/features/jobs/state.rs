//! Feature state and non-rendering logic.

use super::worker::{self, ChannelObserver, Kind as WorkerKind, Outcome, Worker};
use crate::services::{
    operation_changes::Changes, scan_receipts::Recycled, tasks::TaskError, wake::Wake,
};
use crate::ui::routing::Window;
use lucis_rover_core::{path::display_path, path_serde};
use lucis_rover_ops::{
    exec::{
        Conflict, Control, ErrorChoice, Options, Policy, Progress, Report, Resolution, StepError,
    },
    journal::{Direction, Journal, Pending},
    names::{is_within, same_path},
    plan::{Kind, Plan, display_name},
    step::{LinkKind, Step},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, mpsc::Sender},
    time::{Duration, Instant},
};

pub(crate) const JOURNAL_FILE: &str = "journal.json";

pub(crate) const QUEUE_FILE: &str = "queue.json";

pub(crate) const TOAST_TIME: Duration = Duration::from_secs(8);

pub(super) enum JobEvent {
    Progress(Progress),
    Conflict(Box<Conflict>, Sender<(Resolution, bool)>),
    Error(Box<StepError>, Sender<ErrorChoice>),
}

#[derive(Debug)]
pub(super) enum StartError {
    Active,
    Spawn(TaskError),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum What {
    Transfer {
        kind: Kind,
        sources: Vec<PathBuf>,
        dest: PathBuf,
    },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    /// Items put back from the Recycle Bin, by original path.
    Restore(Vec<PathBuf>),
    Undo {
        entry: u64,
        label: String,
    },
    Redo {
        entry: u64,
        label: String,
    },
    NewFolder {
        directory: PathBuf,
        path: Option<PathBuf>,
        side: usize,
    },
    Rename {
        src: PathBuf,
        dst: PathBuf,
        side: usize,
        is_dir: bool,
    },
    BatchRename {
        count: usize,
        folder: PathBuf,
        side: usize,
    },
    Compress {
        sources: Vec<PathBuf>,
        dest: PathBuf,
        pack: crate::zipjob::Pack,
    },
    Sync {
        left: PathBuf,
        right: PathBuf,
        count: usize,
    },
    Extract {
        archive: PathBuf,
        /// Chosen by the worker (it depends on the archive's contents).
        dest: Option<PathBuf>,
    },
    Links {
        kind: LinkKind,
        count: usize,
        folder: PathBuf,
    },
}

impl What {
    pub(super) fn is_history(&self) -> bool {
        matches!(self, Self::Undo { .. } | Self::Redo { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Planning,
    /// Waiting in the preview dialog.
    Review,
    /// Waiting for another job on the same drive.
    Queued,
    Running,
}

pub(crate) struct Job {
    pub id: u64,
    pub what: What,
    pub control: Arc<Control>,
    pub phase: Phase,
    pub plan: Option<Plan>,
    pub options: Options,
    pub(super) volumes: Vec<String>,
    pub progress: Progress,
    pub started: Option<Instant>,
    /// Smoothed bytes per second.
    pub speed: f64,
    pub(super) sample: Option<(Instant, u64)>,
    pub conflict: Option<(Conflict, Sender<(Resolution, bool)>)>,
    pub error: Option<(StepError, Sender<ErrorChoice>)>,
    /// "Do this for all remaining conflicts" checkbox state.
    pub apply_all: bool,
    /// A Cut revision is cleared only after complete confirmed transfer, if unchanged.
    pub(super) cut_clipboard: Option<lucis_rover_platform::clipboard::Sequence>,
    /// Copy or move as asked (`None`: decided by the drives), kept for the saved queue.
    pub(super) requested: Option<Kind>,
    /// "Start now": runs even while the queue is on hold or the drive is busy.
    pub(super) forced: bool,
    pub(super) scan_origins: ScanOrigins,
    pub(super) changes: Changes,
    pub(super) worker: Option<Worker>,
    pub(super) history: Option<Pending>,
    /// The window that started it, which shows its questions and toast (`None`: none did).
    pub(crate) window: Option<Window>,
}

#[derive(Default)]
pub(super) struct ScanOrigins {
    pub(super) duplicates: Option<u64>,
    pub(super) disk_usage: Option<u64>,
}

/// An unfinished transfer kept in `queue.json` so it survives closing the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedTransfer {
    pub kind: Option<Kind>,
    #[serde(with = "path_serde::vec")]
    pub sources: Vec<PathBuf>,
    #[serde(with = "path_serde")]
    pub dest: PathBuf,
    #[serde(default)]
    pub policy: Policy,
    #[serde(default)]
    pub verify: bool,
    /// It was running when the app closed, so part of it may already be done.
    #[serde(default)]
    pub interrupted: bool,
}

impl SavedTransfer {
    pub fn title(&self) -> String {
        let verb = match self.kind {
            Some(Kind::Move) => "Move",
            _ => "Copy",
        };
        format!(
            "{verb} {} to {}",
            items(&self.sources),
            folder_name(&self.dest)
        )
    }
}

impl Job {
    pub(super) fn new(id: u64, what: What, phase: Phase) -> Self {
        Self {
            id,
            what,
            control: Arc::new(Control::default()),
            phase,
            plan: None,
            options: Options::default(),
            volumes: Vec::new(),
            progress: Progress::default(),
            started: None,
            speed: 0.0,
            sample: None,
            conflict: None,
            error: None,
            apply_all: false,
            cut_clipboard: None,
            requested: None,
            forced: false,
            scan_origins: ScanOrigins::default(),
            changes: Changes::default(),
            worker: None,
            history: None,
            window: None,
        }
    }

    pub(super) fn start_worker(
        &mut self,
        kind: WorkerKind,
        wake: &Wake,
        work: impl FnOnce(&mut ChannelObserver) -> Outcome + Send + 'static,
    ) -> Result<(), StartError> {
        if self.worker.is_some() {
            return Err(StartError::Active);
        }
        self.worker =
            Some(Worker::spawn(kind, self.control.clone(), wake, work).map_err(StartError::Spawn)?);
        Ok(())
    }

    pub(super) fn poll_worker(&mut self) {
        let updates = self.worker.as_mut().map(Worker::poll).unwrap_or_default();
        for event in updates {
            match event {
                JobEvent::Progress(progress) => {
                    self.progress = progress;
                    self.update_speed();
                }
                JobEvent::Conflict(conflict, reply) => {
                    if self.control.is_cancelled() {
                        let _ = reply.send((Resolution::Skip, false));
                    } else {
                        self.apply_all = false;
                        self.conflict = Some((*conflict, reply));
                    }
                }
                JobEvent::Error(error, reply) => {
                    if self.control.is_cancelled() {
                        let _ = reply.send(ErrorChoice::Cancel);
                    } else {
                        self.error = Some((*error, reply));
                    }
                }
            }
        }
    }

    pub(super) fn take_worker_outcome(&mut self) -> Option<Outcome> {
        let worker = self.worker.as_mut()?;
        let kind = worker.kind;
        let completion = worker.take_finished()?;
        self.worker = None;
        Some(match (completion.outcome, completion.error) {
            (Some(Outcome::Finished(mut report)), Some(error)) => {
                report
                    .errors
                    .push(worker::failure(self.worker_context(), error.to_string()));
                report.cancelled = true;
                Outcome::Finished(report)
            }
            (Some(outcome), None) => outcome,
            (_, error) => Outcome::Finished(Box::new(self.failed_worker(
                error.map_or_else(
                    || "The background operation stopped without its outcome.".into(),
                    |error| error.to_string(),
                ),
                kind.mutates(),
            ))),
        })
    }

    fn worker_context(&self) -> PathBuf {
        if !self.progress.current.as_os_str().is_empty() {
            return self.progress.current.clone();
        }
        match &self.what {
            What::Transfer { dest, .. } | What::Compress { dest, .. } => dest.clone(),
            What::Trash(paths) | What::Delete(paths) | What::Restore(paths) => {
                paths.first().cloned().unwrap_or_default()
            }
            What::NewFolder { directory, .. } => directory.clone(),
            What::Rename { src, .. } => src.clone(),
            What::BatchRename { folder, .. } | What::Links { folder, .. } => folder.clone(),
            What::Sync { left, .. } => left.clone(),
            What::Extract { archive, .. } => archive.clone(),
            What::Undo { .. } | What::Redo { .. } => self
                .changes
                .paths()
                .next()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
        }
    }

    fn failed_worker(&self, reason: String, unconfirmed: bool) -> Report {
        Report {
            errors: vec![worker::failure(self.worker_context(), reason)],
            cancelled: unconfirmed || self.control.is_cancelled(),
            irreversible: unconfirmed,
            uncertain_paths: if unconfirmed {
                self.changes.paths().map(Path::to_path_buf).collect()
            } else {
                Vec::new()
            },
            ..Report::default()
        }
    }

    pub(super) fn failed_to_start(&self, error: TaskError, journal: &Journal) -> Report {
        let mut report = self.failed_worker(error.to_string(), false);
        report.remaining = self
            .history
            .as_ref()
            .map(|pending| pending.steps().to_vec())
            .or_else(|| match &self.what {
                What::Undo { entry, .. } => journal.get(*entry).map(|entry| entry.undo.clone()),
                What::Redo { entry, .. } => journal.get(*entry).map(|entry| entry.redo.clone()),
                _ => None,
            })
            .unwrap_or_default();
        report
    }

    pub(super) fn recycled(&self, report: &Report) -> Recycled {
        let uncertain = report
            .uncertain_trash
            .iter()
            .chain(&report.uncertain_copy)
            .chain(&report.uncertain_paths)
            .cloned();
        let What::Trash(requested) = &self.what else {
            return Recycled::default().with_uncertain(uncertain);
        };
        Recycled::new(
            report
                .undo
                .iter()
                .filter_map(|step| match step {
                    Step::Restore(tickets) => Some(tickets),
                    _ => None,
                })
                .flatten()
                .map(|ticket| ticket.original.clone()),
        )
        .with_requests(requested.iter().cloned())
        .with_uncertain(uncertain)
    }

    pub(super) fn recycle_fallback_paths(&self, report: &Report) -> Vec<PathBuf> {
        let What::Trash(requested) = &self.what else {
            return Vec::new();
        };
        if report.cancelled
            || !report
                .errors
                .iter()
                .any(|error| error.action == "move to the Recycle Bin")
        {
            return Vec::new();
        }

        let recycled = self.recycled(report);
        let uncertain = report
            .uncertain_trash
            .iter()
            .chain(&report.uncertain_copy)
            .chain(&report.uncertain_paths);
        let mut fallback = Vec::new();
        for path in report.remaining.iter().flat_map(|step| match step {
            Step::Trash(paths) => paths.as_slice(),
            _ => &[],
        }) {
            if !requested.contains(path)
                || recycled.contains(path)
                || fallback.contains(path)
                || uncertain.clone().any(|other| {
                    same_path(path, other) || is_within(path, other) || is_within(other, path)
                })
            {
                continue;
            }
            fallback.push(path.clone());
        }
        fallback
    }

    /// What the job is doing, e.g. "Copying 3 items to Documents".
    pub fn title(&self) -> String {
        match &self.what {
            What::Transfer {
                kind,
                sources,
                dest,
            } => format!(
                "{} {} to {}",
                if *kind == Kind::Copy {
                    "Copying"
                } else {
                    "Moving"
                },
                items(sources),
                folder_name(dest)
            ),
            What::Trash(p) => format!("Moving {} to the Recycle Bin", items(p)),
            What::Delete(p) => format!("Deleting {}", items(p)),
            What::Restore(p) => format!("Restoring {} from the Recycle Bin", items(p)),
            What::Undo { label, .. } => format!("Undoing \"{label}\""),
            What::Redo { label, .. } => format!("Redoing \"{label}\""),
            What::NewFolder {
                directory, path, ..
            } => path.as_ref().map_or_else(
                || format!("Creating a folder in {}", folder_name(directory)),
                |path| format!("Creating folder \"{}\"", display_name(path)),
            ),
            What::Rename { src, dst, .. } => format!(
                "Renaming \"{}\" to \"{}\"",
                display_name(src),
                display_name(dst)
            ),
            What::BatchRename { count, folder, .. } => {
                format!("Renaming {count} items in {}", folder_name(folder))
            }
            What::Compress { sources, dest, .. } => {
                format!(
                    "Compressing {} to \"{}\"",
                    items(sources),
                    display_name(dest)
                )
            }
            What::Extract { archive, .. } => format!("Extracting \"{}\"", display_name(archive)),
            What::Sync { left, right, count } => format!(
                "Syncing {count} items between {} and {}",
                folder_name(left),
                folder_name(right)
            ),
            What::Links {
                kind,
                count,
                folder,
            } => format!(
                "Creating {} in {}",
                links_phrase(*kind, *count),
                folder_name(folder)
            ),
        }
    }

    /// The journal label once finished, e.g. "Copied 3 items to Documents".
    pub(super) fn done_label(&self) -> String {
        match &self.what {
            What::Transfer {
                kind,
                sources,
                dest,
            } => format!(
                "{} {} to {}",
                if *kind == Kind::Copy {
                    "Copied"
                } else {
                    "Moved"
                },
                items(sources),
                folder_name(dest)
            ),
            What::Trash(p) => format!("Moved {} to the Recycle Bin", items(p)),
            What::Delete(p) => format!("Deleted {} permanently", items(p)),
            What::Restore(p) => format!("Restored {} from the Recycle Bin", items(p)),
            What::Undo { label, .. } => format!("Undid \"{label}\""),
            What::Redo { label, .. } => format!("Redid \"{label}\""),
            What::NewFolder { path, .. } => path.as_ref().map_or_else(
                || "Created a folder".to_owned(),
                |path| format!("Created folder \"{}\"", display_name(path)),
            ),
            What::Rename { src, dst, .. } => format!(
                "Renamed \"{}\" to \"{}\"",
                display_name(src),
                display_name(dst)
            ),
            What::BatchRename { count, folder, .. } => {
                format!("Renamed {count} items in {}", folder_name(folder))
            }
            What::Compress { sources, dest, .. } => {
                format!(
                    "Compressed {} to \"{}\"",
                    items(sources),
                    display_name(dest)
                )
            }
            What::Extract { archive, dest } => match dest {
                Some(dest) => format!(
                    "Extracted \"{}\" to \"{}\"",
                    display_name(archive),
                    display_name(dest)
                ),
                None => format!("Extracted \"{}\"", display_name(archive)),
            },
            What::Sync { left, right, count } => format!(
                "Synced {count} items between {} and {}",
                folder_name(left),
                folder_name(right)
            ),
            What::Links {
                kind,
                count,
                folder,
            } => format!(
                "Created {} in {}",
                links_phrase(*kind, *count),
                folder_name(folder)
            ),
        }
    }

    pub fn has_question(&self) -> bool {
        self.conflict.is_some() || self.error.is_some()
    }

    pub fn forced(&self) -> bool {
        self.forced
    }

    /// Seconds left at the current speed.
    pub fn eta(&self) -> Option<f64> {
        let left = self
            .progress
            .bytes_total
            .saturating_sub(self.progress.bytes_done);
        (self.speed > 1.0 && left > 0).then_some(left as f64 / self.speed)
    }

    pub(super) fn update_speed(&mut self) {
        let now = Instant::now();
        let bytes = self.progress.bytes_done;
        match self.sample {
            Some((t, b)) if now.duration_since(t) >= Duration::from_millis(500) => {
                let rate = bytes.saturating_sub(b) as f64 / now.duration_since(t).as_secs_f64();
                self.speed = if self.speed == 0.0 {
                    rate
                } else {
                    self.speed * 0.7 + rate * 0.3
                };
                self.sample = Some((now, bytes));
            }
            None => self.sample = Some((now, bytes)),
            _ => {}
        }
    }

    pub(super) fn unfinished_transfer(&self) -> Option<SavedTransfer> {
        if self.control.is_cancelled() {
            return None;
        }
        let What::Transfer {
            kind,
            sources,
            dest,
        } = &self.what
        else {
            return None;
        };
        Some(SavedTransfer {
            kind: if self.phase == Phase::Planning {
                self.requested
            } else {
                Some(*kind)
            },
            sources: sources.clone(),
            dest: dest.clone(),
            policy: self.options.policy,
            verify: self.options.verify,
            interrupted: self.phase == Phase::Running,
        })
    }

    /// Stops the job, answering any open question so the worker isn't left waiting.
    pub fn cancel(&mut self) {
        self.control.cancel();
        self.control.set_paused(false);
        if let Some((_, reply)) = self.conflict.take() {
            let _ = reply.send((Resolution::Skip, true));
        }
        if let Some((_, reply)) = self.error.take() {
            let _ = reply.send(ErrorChoice::Cancel);
        }
    }
}

/// `"name"` for one item, `N items` otherwise.
/// "a symbolic link", "3 junctions".
pub(super) fn links_phrase(kind: LinkKind, count: usize) -> String {
    if count == 1 {
        format!("a {}", kind.noun())
    } else {
        format!("{count} {}s", kind.noun())
    }
}

pub(crate) fn items(paths: &[PathBuf]) -> String {
    match paths {
        [one] => format!("\"{}\"", display_name(one)),
        many => format!("{} items", many.len()),
    }
}

pub(super) fn folder_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| display_path(p))
}

/// A finished-operation message with an optional Undo button.
pub(crate) struct Toast {
    pub text: String,
    pub details: Vec<String>,
    /// Journal entry the Undo button reverses.
    pub undo: Option<u64>,
    pub at: Instant,
    /// Errors stay until dismissed.
    pub sticky: bool,
    /// The window that started the operation, which shows this.
    pub window: Option<Window>,
}

/// Inline rename in progress.
pub(crate) struct Rename {
    pub path: PathBuf,
    pub text: String,
    /// Focus and select the name (without extension) the next time the field is shown.
    pub focus: bool,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeletePrompt {
    Recycle,
    Permanent,
    NoBin,
    FailedRecycle,
}

/// Waiting for an explicit recycle or permanent-delete decision.
pub(crate) struct ConfirmDelete {
    pub paths: Vec<PathBuf>,
    pub prompt: DeletePrompt,
    /// The listing entries of the selection, when known: the dialog's icons and sizes, so it
    /// never reads the disk. Paths without one show a plain icon and no size.
    pub entries: Vec<lucis_rover_core::entry::Entry>,
}

#[derive(Default)]
pub(crate) struct Ops {
    pub jobs: Vec<Job>,
    pub(super) next_job: u64,
    pub journal: Journal,
    pub toast: Option<Toast>,
    pub confirm: Option<ConfirmDelete>,
    pending_delete_confirmations: VecDeque<ConfirmDelete>,
    /// Close was requested while jobs were running.
    pub confirm_quit: bool,
    pub quitting: bool,
    pub programs: crate::services::lock_holders::Programs,
    /// Transfers left unfinished last time, waiting for Resume or Discard.
    pub saved: Vec<SavedTransfer>,
    /// Queue on hold: queued transfers wait until it's released.
    pub held: bool,
    pub(super) journal_error: Option<String>,
    pub(super) queue_error: Option<String>,
    frozen_queue: Option<Vec<SavedTransfer>>,
}

impl Ops {
    pub(super) fn request_delete_confirmation(&mut self, confirm: ConfirmDelete) {
        if self.confirm.is_none() {
            self.confirm = Some(confirm);
        } else {
            self.pending_delete_confirmations.push_back(confirm);
        }
    }

    pub(super) fn show_next_delete_confirmation(&mut self) {
        if self.confirm.is_none() {
            self.confirm = self.pending_delete_confirmations.pop_front();
        }
    }

    pub(crate) fn from_saved(journal: Journal, saved: Vec<SavedTransfer>) -> Self {
        Self {
            journal,
            saved,
            ..Self::default()
        }
    }

    /// The transfer panel has something to show.
    pub fn panel_visible(&self) -> bool {
        !self.saved.is_empty()
            || self.active().next().is_some()
            || self.programs.is_busy()
            || self.programs.error().is_some()
            || self.programs.report().is_some()
            || self.history_notice().is_some()
    }

    pub(super) fn history_notice(&self) -> Option<&'static str> {
        self.journal
            .replay_block_reason(Direction::Undo)
            .or_else(|| self.journal.replay_block_reason(Direction::Redo))
    }

    pub fn queued(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| j.phase == Phase::Queued)
            .count()
    }

    /// Transfers that aren't finished: restored but not resumed, waiting, or running.
    pub(super) fn unfinished(&self) -> Vec<SavedTransfer> {
        let mut list = self.saved.clone();
        list.extend(self.jobs.iter().filter_map(Job::unfinished_transfer));
        list
    }

    #[cfg(test)]
    pub(crate) fn queue_snapshot(&self) -> Vec<SavedTransfer> {
        self.frozen_queue
            .clone()
            .unwrap_or_else(|| self.unfinished())
    }

    pub(crate) fn save_queue(
        &mut self,
        write: impl FnOnce(&Vec<SavedTransfer>) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.quitting {
            return Ok(());
        }
        let result = write(&self.unfinished());
        self.queue_error = result.as_ref().err().cloned();
        result
    }

    pub(crate) fn save_journal(
        &mut self,
        write: impl FnOnce(&Journal) -> Result<(), String>,
    ) -> Result<(), String> {
        let result = write(&self.journal);
        self.journal_error = result.as_ref().err().cloned();
        result
    }

    pub(crate) fn observe_persistence(&mut self, journal: Option<&str>, queue: Option<&str>) {
        if self.journal_error.as_deref() != journal {
            self.journal_error = journal.map(str::to_owned);
        }
        if self.queue_error.as_deref() != queue {
            self.queue_error = queue.map(str::to_owned);
        }
    }

    pub(crate) fn persistence_pending(&self) -> bool {
        self.journal_error.is_some() || self.queue_error.is_some()
    }

    pub(crate) fn journal_error(&self) -> Option<&str> {
        self.journal_error.as_deref()
    }

    pub(crate) fn queue_error(&self) -> Option<&str> {
        self.queue_error.as_deref()
    }

    pub(crate) fn begin_quit(
        &mut self,
        write_journal: impl FnOnce(&Journal) -> Result<(), String>,
        write_queue: impl FnOnce(&Vec<SavedTransfer>) -> Result<(), String>,
    ) -> Result<(), String> {
        self.save_journal(write_journal)?;
        if self.quitting {
            self.confirm_quit = false;
            return Ok(());
        }
        self.save_queue(write_queue)?;
        self.freeze_for_quit();
        Ok(())
    }

    pub(crate) fn arm_queued(
        &mut self,
        i: usize,
        write: impl FnOnce(&Vec<SavedTransfer>) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.quitting {
            return Err("The application is closing; no transfer was started.".into());
        }
        let job = self.jobs.get_mut(i).ok_or("The queued transfer changed.")?;
        if job.phase != Phase::Queued || job.worker.is_some() {
            return Err("The transfer is not ready to start.".into());
        }
        job.phase = Phase::Running;
        if let Err(error) = self.save_queue(write) {
            self.jobs[i].phase = Phase::Queued;
            return Err(error);
        }
        Ok(())
    }

    fn freeze_for_quit(&mut self) {
        self.frozen_queue = Some(self.unfinished());
        self.confirm_quit = false;
        self.quitting = true;
        for job in &mut self.jobs {
            job.cancel();
        }
        self.jobs.retain(|job| {
            job.worker.is_some() || matches!(job.phase, Phase::Running | Phase::Planning)
        });
    }

    pub(crate) fn cancel_closing(&mut self) {
        if let Some(saved) = self.frozen_queue.take() {
            self.saved = saved;
        }
        self.confirm_quit = false;
        self.quitting = false;
    }

    pub fn active(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter().filter(|j| j.phase != Phase::Review)
    }

    pub fn busy(&self) -> bool {
        self.jobs_running() || self.programs.is_busy()
    }

    pub(crate) fn jobs_running(&self) -> bool {
        self.jobs
            .iter()
            .any(|j| j.worker.is_some() || matches!(j.phase, Phase::Running | Phase::Planning))
    }

    pub(super) fn history_busy(&self) -> bool {
        self.jobs.iter().any(|job| job.what.is_history())
    }

    pub(crate) fn mutation_block_reason(&self) -> Option<&'static str> {
        if self.quitting {
            Some(
                "Closing is waiting for operations to finish. Choose Keep running before starting another operation.",
            )
        } else if self.persistence_pending() {
            Some(
                "Resolve the saved operation history or transfer queue before another file change. Existing inputs and live state have been retained.",
            )
        } else if self.history_busy() {
            Some("Wait for Undo or Redo to finish before starting another file operation.")
        } else if self.programs.is_closing() {
            Some(
                "Wait for the accepted Windows program-close request before starting another operation.",
            )
        } else {
            None
        }
    }

    pub(crate) fn history_block_reason(&self) -> Option<&'static str> {
        self.mutation_block_reason().or_else(|| {
            self.busy()
                .then_some("Wait for the current file operations to finish before Undo or Redo.")
        })
    }

    pub(super) fn dismiss_job(&mut self, id: u64) {
        let Some(i) = self.jobs.iter().position(|job| job.id == id) else {
            return;
        };
        let job = &mut self.jobs[i];
        job.cancel();
        if job.worker.is_none() && !matches!(job.phase, Phase::Running | Phase::Planning) {
            self.jobs.remove(i);
        }
    }

    pub(crate) fn gate_close(&mut self, saving: bool, unsaved: bool) -> bool {
        let blocked = self.busy() || saving || unsaved || self.persistence_pending();
        if blocked && !self.quitting {
            self.confirm_quit = true;
        }
        blocked
    }

    pub(crate) fn quit_ready(&self, saving: bool) -> bool {
        self.quitting && !self.busy() && !saving && !self.persistence_pending()
    }

    /// The window that started the first job asking the user something.
    pub(crate) fn asking_window(&self) -> Option<Window> {
        self.jobs
            .iter()
            .find(|j| j.phase == Phase::Review || j.has_question())
            .and_then(|j| j.window)
    }

    /// A dialog is waiting for the user (keyboard shortcuts pause meanwhile).
    pub fn modal_open(&self) -> bool {
        self.confirm.is_some()
            || self.confirm_quit
            || self.quitting
            || self.programs.visible()
            || self
                .jobs
                .iter()
                .any(|j| j.phase == Phase::Review || j.has_question())
    }

    pub(super) fn retry_after_programs(
        &mut self,
        request: &crate::services::lock_holders::Request,
        close_requested: bool,
    ) -> Result<bool, String> {
        if close_requested || self.quitting || self.confirm_quit {
            return Ok(false);
        }
        let Some(job) = self.jobs.iter_mut().find(|job| job.id == request.job) else {
            return Ok(false);
        };
        if job.control.is_cancelled() {
            return Ok(false);
        }
        let Some((error, reply)) = &job.error else {
            return Ok(false);
        };
        if error.path != request.path {
            return Ok(false);
        }
        reply.send(ErrorChoice::Retry).map_err(|_| {
            "Programs finished closing, but the original operation is no longer waiting; it was not retried.".to_owned()
        })?;
        job.error = None;
        Ok(true)
    }
}

pub(super) fn can_clear_cut_clipboard(report: &Report) -> bool {
    report.done > 0
        && report.skipped == 0
        && !report.cancelled
        && report.errors.is_empty()
        && report.remaining.is_empty()
        && report.uncertain_trash.is_empty()
        && report.uncertain_copy.is_empty()
        && report.uncertain_paths.is_empty()
}

pub(super) fn should_open_inline_rename(
    current: Option<&Path>,
    parent: &Path,
    rename_open: bool,
) -> bool {
    !rename_open && current.is_some_and(|current| same_path(current, parent))
}

#[cfg(test)]
mod tests {
    use super::should_open_inline_rename;
    use std::path::Path;

    #[test]
    fn cut_clipboard_is_retained_for_incomplete_or_uncertain_transfers() {
        use super::*;
        let complete = || Report {
            done: 1,
            ..Report::default()
        };
        assert!(can_clear_cut_clipboard(&complete()));
        for variant in 0..8 {
            let mut report = complete();
            match variant {
                0 => report.cancelled = true,
                1 => report.skipped = 1,
                2 => report.remaining.push(Step::Delete(r"C:\owned".into())),
                3 => report.uncertain_copy.push(r"C:\owned".into()),
                4 => report.uncertain_trash.push(r"C:\owned".into()),
                5 => report.uncertain_paths.push(r"C:\owned".into()),
                6 => {
                    report = Job::new(1, What::Trash(vec![]), Phase::Running)
                        .failed_worker("owned failure".into(), false);
                    report.done = 1;
                }
                _ => report.done = 0,
            }
            assert!(!can_clear_cut_clipboard(&report), "{report:?}");
        }
    }

    #[test]
    fn repeated_close_waits_for_cancelled_jobs_instead_of_bypassing_the_guard() {
        use super::*;
        let mut ops = Ops::default();
        ops.jobs
            .push(Job::new(1, What::Trash(vec![]), Phase::Running));
        assert!(ops.gate_close(false, false) && ops.confirm_quit);
        ops.quitting = true;
        ops.confirm_quit = false;
        ops.jobs[0].cancel();
        assert!(ops.gate_close(false, false));
        assert!(!ops.confirm_quit && !ops.quit_ready(false));
        ops.jobs.clear();
        assert!(!ops.gate_close(false, false));
        assert!(ops.quit_ready(false));
    }

    #[test]
    fn close_protects_saves_and_unsaved_comparisons_without_transfer_jobs() {
        use super::*;
        let mut ops = Ops::default();
        assert!(ops.gate_close(false, true) && ops.confirm_quit);
        ops.quitting = true;
        ops.confirm_quit = false;
        assert!(ops.gate_close(true, false));
        assert!(!ops.confirm_quit && !ops.quit_ready(true));
        assert!(ops.quit_ready(false));
    }

    #[test]
    fn inline_rename_only_opens_in_the_original_folder_when_no_edit_is_active() {
        let parent = Path::new(r"C:\Users\me\Documents");
        assert!(should_open_inline_rename(Some(parent), parent, false));
        assert!(!should_open_inline_rename(
            Some(Path::new(r"C:\Users\me\Downloads")),
            parent,
            false
        ));
        assert!(!should_open_inline_rename(Some(parent), parent, true));
        assert!(!should_open_inline_rename(None, parent, false));
    }

    #[test]
    #[cfg(windows)]
    fn native_json_queue_retains_selected_paths_and_native_destination() {
        use super::*;
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};

        let native = PathBuf::from(r"\\?\C:\selected").join(OsString::from_wide(&[
            0xd800,
            b'.'.into(),
            b' '.into(),
        ]));
        let saved = vec![SavedTransfer {
            kind: Some(Kind::Move),
            sources: vec![native.clone(), r"\\server\share\ordinary".into()],
            dest: native.join(OsString::from_wide(&[0xdc00])),
            policy: Policy::KeepBoth,
            verify: true,
            interrupted: true,
        }];
        let json = serde_json::to_string(&saved).expect("native queue must serialize");
        let restored: Vec<SavedTransfer> =
            serde_json::from_str(&json).expect("native queue must deserialize");
        assert_eq!(restored, saved);
    }

    #[test]
    fn unfinished_transfers_are_saved_in_order() {
        use super::*;
        let transfer = |kind, name: &str| What::Transfer {
            kind,
            sources: vec![PathBuf::from(format!(r"C:\src\{name}"))],
            dest: PathBuf::from(r"D:\dst"),
        };
        let mut ops = Ops::default();
        let mut planning = Job::new(1, transfer(Kind::Copy, "a"), Phase::Planning);
        planning.requested = None;
        let mut running = Job::new(2, transfer(Kind::Move, "b"), Phase::Running);
        running.options.verify = true;
        let cancelled = Job::new(3, transfer(Kind::Copy, "c"), Phase::Queued);
        cancelled.control.cancel();
        let trash = Job::new(4, What::Trash(vec![]), Phase::Running);
        ops.jobs = vec![planning, running, cancelled, trash];
        let saved = ops.unfinished();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].kind, None);
        assert!(!saved[0].interrupted);
        assert_eq!(saved[1].kind, Some(Kind::Move));
        assert!(saved[1].interrupted && saved[1].verify);
        let json = serde_json::to_string(&saved).unwrap();
        let back: Vec<SavedTransfer> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, saved);
    }

    #[test]
    fn only_confirmed_trash_tickets_count_even_in_partial_cancelled_reports() {
        use super::*;
        use lucis_rover_ops::step::Ticket;
        let requested = [PathBuf::from(r"C:\scan\a"), PathBuf::from(r"C:\scan\b")];
        let trash = Job::new(1, What::Trash(requested.to_vec()), Phase::Running);
        let failed = Report {
            done: 1,
            ..Report::default()
        };
        assert_eq!(trash.recycled(&failed).paths().count(), 0);
        let partial = Report {
            undo: vec![Step::Restore(vec![Ticket {
                original: requested[0].clone(),
                handle: PathBuf::from("owned-fake-ticket"),
            }])],
            cancelled: true,
            ..Report::default()
        };
        let recycled = trash.recycled(&partial);
        assert!(recycled.contains(&requested[0]));
        assert!(!recycled.contains(&requested[1]));
        let overwrite = Job::new(
            2,
            What::Transfer {
                kind: Kind::Copy,
                sources: vec![PathBuf::from(r"D:\source")],
                dest: PathBuf::from(r"C:\scan"),
            },
            Phase::Running,
        );
        assert_eq!(overwrite.recycled(&partial).paths().count(), 0);
        let roots = [PathBuf::from(r"C:\scan")];
        for uncertain in [
            Report {
                uncertain_trash: vec![requested[1].clone()],
                ..Report::default()
            },
            Report {
                uncertain_copy: vec![requested[1].clone()],
                ..Report::default()
            },
            Report {
                uncertain_paths: vec![requested[1].clone()],
                ..Report::default()
            },
        ] {
            for job in [&trash, &overwrite] {
                let recycled = job.recycled(&uncertain);
                assert_eq!(recycled.paths().count(), 0);
                assert_eq!(
                    recycled.update_for(&roots, Some(7), Some(7)),
                    crate::services::scan_receipts::ScanUpdate::Rescan
                );
            }
        }
    }

    #[test]
    fn recycle_fallback_includes_only_known_unrecycled_remaining_paths() {
        use super::*;

        let failed = PathBuf::from(r"C:\scan\failed.txt");
        let confirmed = PathBuf::from(r"C:\scan\confirmed.txt");
        let uncertain = PathBuf::from(r"C:\scan\uncertain.txt");
        let requested = vec![failed.clone(), confirmed.clone(), uncertain.clone()];
        let job = Job::new(1, What::Trash(requested), Phase::Running);
        let report = Report {
            undo: vec![Step::Restore(vec![lucis_rover_ops::step::Ticket {
                original: confirmed.clone(),
                handle: PathBuf::from("owned-fake-ticket"),
            }])],
            errors: vec![StepError {
                action: "move to the Recycle Bin",
                path: failed.clone(),
                kind: lucis_rover_core::error::FsErrorKind::Other,
                reason: "injected failure".into(),
                detail: "injected failure".into(),
                holders: Vec::new(),
            }],
            remaining: vec![Step::Trash(vec![
                failed.clone(),
                confirmed,
                uncertain.clone(),
            ])],
            uncertain_trash: vec![uncertain],
            ..Report::default()
        };
        assert_eq!(job.recycle_fallback_paths(&report), vec![failed]);

        let cancelled = Report {
            cancelled: true,
            ..report
        };
        assert!(job.recycle_fallback_paths(&cancelled).is_empty());
    }

    #[test]
    fn recycle_fallback_excludes_a_parent_with_an_uncertain_child() {
        use super::*;

        let folder = PathBuf::from(r"C:\scan\folder");
        let child = folder.join("child.txt");
        let job = Job::new(1, What::Trash(vec![folder.clone()]), Phase::Running);
        let report = Report {
            errors: vec![StepError {
                action: "move to the Recycle Bin",
                path: folder.clone(),
                kind: lucis_rover_core::error::FsErrorKind::Other,
                reason: "injected failure".into(),
                detail: "injected failure".into(),
                holders: Vec::new(),
            }],
            remaining: vec![Step::Trash(vec![folder])],
            uncertain_trash: vec![child],
            ..Report::default()
        };
        assert!(job.recycle_fallback_paths(&report).is_empty());
    }

    #[test]
    fn delete_confirmations_are_queued_without_replacing_the_active_prompt() {
        use super::*;

        let mut ops = Ops::default();
        let first = ConfirmDelete {
            paths: vec![PathBuf::from("first")],
            prompt: DeletePrompt::Recycle,
            entries: Vec::new(),
        };
        let second = ConfirmDelete {
            paths: vec![PathBuf::from("second")],
            prompt: DeletePrompt::NoBin,
            entries: Vec::new(),
        };
        ops.request_delete_confirmation(first);
        ops.request_delete_confirmation(second);
        assert_eq!(
            ops.confirm.as_ref().map(|confirm| confirm.prompt),
            Some(DeletePrompt::Recycle)
        );
        ops.confirm = None;
        ops.show_next_delete_confirmation();
        assert_eq!(
            ops.confirm.as_ref().map(|confirm| confirm.prompt),
            Some(DeletePrompt::NoBin)
        );
    }
}
