//! File operations in the background: planning, a transfer queue that runs one job per drive at a
//! time, questions to the user (name clashes, errors), results, and the undo journal.
//! The dialogs and the transfer panel are drawn in `view.rs`.

mod presentation;

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use eframe::egui;
use lucis_rover_ops::{
    exec::{self, Observer, Policy, Report, StepError},
    journal::{Direction, Pending},
    names::{UniqueStyle, invalid_name_reason, special_name_warning, unique_path},
    plan::{self, Kind, display_name},
    platform::Platform,
    step::{LinkKind, Step},
};

use crate::{
    app::{App, Mutation},
    services::operation_changes::Changes,
    ui::widgets::Severity,
    winops::{self, WinPlatform},
};

use super::{
    state::*,
    worker::{self, ChannelObserver, Kind as WorkerKind, Outcome},
};

impl App {
    pub(crate) fn poll_program_requests(&mut self) -> Vec<String> {
        let mut update = self.features.ops.programs.poll();
        if update.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
            self.cancel_quit();
        }
        if let Some(request) = update.completed {
            let close_requested = self.ctx.input(|input| input.viewport().close_requested());
            match self.features.ops.retry_after_programs(&request, close_requested) {
                Ok(true) => {
                    if let Err(error) = self.features.ops.programs.dismiss() {
                        update.notices.push(error);
                    }
                }
                Ok(false) => update.notices.push(
                    "The reviewed program request completed. The original operation was not retried while closing or after its question changed.".into()
                ),
                Err(error) => update.notices.push(error),
            }
        }
        update.notices
    }

    pub(super) fn review_programs(&mut self, request: crate::services::lock_holders::Request) {
        if let Err(error) = self
            .features
            .ops
            .programs
            .review(request, &crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(super) fn confirm_programs(&mut self, force: bool) {
        let guard = self
            .features
            .cloud
            .ensure_programs_can_close(self.features.ops.programs.process_ids())
            .and_then(|()| {
                if let Some(reason) = self.mutation_reason(Mutation::ProgramClose) {
                    Err(reason.into())
                } else {
                    Ok(())
                }
            });
        if let Err(error) = guard {
            self.features.ops.programs.reject(error.clone());
            self.notify(error);
            return;
        }
        if let Err(error) = self
            .features
            .ops
            .programs
            .confirm(force, &crate::ui::repaint::wake(&self.ctx))
        {
            self.features.ops.programs.reject(error.clone());
            self.notify(error);
        }
    }

    // ---- starting jobs ------------------------------------------------------------

    fn save_transfer_queue(&mut self) -> bool {
        match self.save_operation_queue() {
            Ok(()) => true,
            Err(error) => {
                self.notify(format!("Couldn't save the unfinished transfers: {error}"));
                false
            }
        }
    }

    fn can_start_operation(&mut self) -> bool {
        if let Some(reason) = self.mutation_reason(Mutation::FileOperation) {
            self.notify(reason);
            false
        } else {
            true
        }
    }

    fn can_start_history(&mut self) -> bool {
        if let Some(reason) = self.mutation_reason(Mutation::History) {
            self.notify(reason);
            false
        } else {
            true
        }
    }

    fn launch_job_worker(
        &mut self,
        i: usize,
        kind: WorkerKind,
        work: impl FnOnce(&mut ChannelObserver) -> Outcome + Send + 'static,
    ) -> bool {
        let wake = crate::ui::repaint::wake(&self.ctx);
        match self.features.ops.jobs[i].start_worker(kind, &wake, work) {
            Ok(()) => true,
            Err(StartError::Active) => {
                self.notify("The current operation worker has not finished yet.");
                false
            }
            Err(StartError::Spawn(error)) => {
                let job = self.features.ops.jobs.remove(i);
                let report = job.failed_to_start(error, &self.features.ops.journal);
                if matches!(kind, WorkerKind::Execution)
                    && let Some(mut transfer) = job.unfinished_transfer()
                {
                    transfer.interrupted = false;
                    self.features.ops.saved.push(transfer);
                }
                self.finish_job(job, report);
                false
            }
        }
    }

    /// Paths of the selected items on side `s`.
    pub(crate) fn selected_paths(&self, s: usize) -> Vec<PathBuf> {
        self.pane(s)
            .selected_entries()
            .map(|e| e.path.clone())
            .collect()
    }

    fn add_job(&mut self, what: What, phase: Phase) -> usize {
        self.features.ops.next_job += 1;
        let mut job = Job::new(self.features.ops.next_job, what, phase);
        job.window = self.windows.routing.origin();
        if matches!(&job.what, What::Trash(_)) {
            job.scan_origins = ScanOrigins {
                duplicates: self
                    .features
                    .dups
                    .as_ref()
                    .and_then(|finder| finder.snapshot()),
                disk_usage: self
                    .features
                    .disk_usage
                    .as_ref()
                    .and_then(|usage| usage.snapshot()),
            };
        }
        self.features.ops.jobs.push(job);
        self.features.ops.jobs.len() - 1
    }

    /// Copies or moves `sources` into `dest`. `kind: None` decides like Explorer's drag and drop:
    /// move on the same drive, copy to another drive.
    pub(crate) fn start_transfer(
        &mut self,
        kind: Option<Kind>,
        sources: Vec<PathBuf>,
        dest: PathBuf,
        cut_clipboard: Option<lucis_rover_platform::clipboard::Sequence>,
    ) -> Option<u64> {
        let id = self.plan_transfer(kind, sources, dest, cut_clipboard);
        if id.is_some() {
            self.save_transfer_queue();
        }
        id
    }

    fn plan_transfer(
        &mut self,
        kind: Option<Kind>,
        sources: Vec<PathBuf>,
        dest: PathBuf,
        cut_clipboard: Option<lucis_rover_platform::clipboard::Sequence>,
    ) -> Option<u64> {
        if !self.can_start_operation() {
            return None;
        }
        if sources.is_empty() {
            self.notify("Select something first.");
            return None;
        }
        let what = What::Transfer {
            kind: kind.unwrap_or(Kind::Copy),
            sources: sources.clone(),
            dest: dest.clone(),
        };
        let i = self.add_job(what, Phase::Planning);
        let job = &mut self.features.ops.jobs[i];
        job.cut_clipboard = cut_clipboard;
        job.requested = kind;
        let (id, control) = (job.id, job.control.clone());
        let launched = self.launch_job_worker(i, WorkerKind::Planning, move |_| {
            if control.is_cancelled() {
                return Outcome::Cancelled;
            }
            let platform = WinPlatform;
            let dest_volume = platform.volume_id(&dest);
            let src_volume = sources.first().and_then(|s| platform.volume_id(s));
            let kind = kind.unwrap_or(if src_volume.is_some() && src_volume == dest_volume {
                Kind::Move
            } else {
                Kind::Copy
            });
            let plan = plan::plan(kind, &sources, &dest, &platform, &control);
            let volumes = [src_volume, dest_volume].into_iter().flatten().collect();
            if control.is_cancelled() {
                Outcome::Cancelled
            } else {
                Outcome::Planned(Box::new(plan), volumes)
            }
        });
        launched.then_some(id)
    }

    /// Runs prepared steps in the background right away (recycle, delete, undo).
    pub(crate) fn start_steps(&mut self, what: What, steps: Vec<Step>, policy: Policy) {
        if what.is_history() {
            self.notify("Undo and Redo must retain their original history before starting.");
            return;
        }
        if !self.can_start_operation() {
            return;
        }
        let i = self.add_job(what, Phase::Running);
        self.features.ops.jobs[i].options.policy = policy;
        self.spawn_execute(i, steps);
    }

    fn start_history(&mut self, pending: Pending) {
        if !self.can_start_history() {
            return;
        }
        let (entry, label) = (pending.entry().id, pending.entry().label.clone());
        let what = match pending.direction() {
            Direction::Undo => What::Undo { entry, label },
            Direction::Redo => What::Redo { entry, label },
        };
        let steps = pending.steps().to_vec();
        let i = self.add_job(what, Phase::Running);
        self.features.ops.jobs[i].history = Some(pending);
        self.features.ops.jobs[i].options.policy = Policy::KeepBoth;
        self.features.ops.toast = None;
        self.spawn_execute(i, steps);
    }

    fn spawn_execute(&mut self, i: usize, steps: Vec<Step>) {
        if self.features.ops.jobs[i].worker.is_some() {
            self.notify("The current operation worker has not finished yet.");
            return;
        }
        let job = &mut self.features.ops.jobs[i];
        job.changes = Changes::from_steps(&steps);
        job.phase = Phase::Running;
        job.started = Some(Instant::now());
        let (control, options) = (job.control.clone(), job.options);
        let copied_from = match &job.what {
            What::Transfer {
                kind: Kind::Copy,
                sources,
                ..
            } => Some(sources.clone()),
            _ => None,
        };
        self.launch_job_worker(i, WorkerKind::Execution, move |observer| {
            let mut report = exec::execute(steps, &WinPlatform, options, &control, observer);
            if let Some(sources) = copied_from {
                keep_linux_modes(&sources, &mut report, &control);
            }
            Outcome::Finished(Box::new(report))
        });
    }

    /// Packs the selection into a new ZIP next to it (Explorer's "Compress to ZIP file").
    pub(crate) fn compress_selected(&mut self, s: usize) {
        let sources = self.selected_paths(s);
        let Some(dest) = crate::zipjob::zip_destination(&sources) else {
            self.notify("Select the files or folders to compress.");
            return;
        };
        self.spawn_zip(What::Compress {
            sources,
            dest,
            pack: crate::zipjob::Pack::default(),
        });
    }

    /// Unpacks each selected archive into a new folder named after it.
    pub(crate) fn extract_selected(&mut self, s: usize) {
        let archives: Vec<PathBuf> = self
            .pane(s)
            .selected_entries()
            .filter(|e| !e.is_dir && crate::archive::is_supported(&e.path))
            .map(|e| e.path.clone())
            .collect();
        if archives.is_empty() {
            self.notify("Select an archive (ZIP, 7z, tar…) to extract.");
        }
        for archive in archives {
            self.spawn_zip(What::Extract {
                archive,
                dest: None,
            });
        }
    }

    pub(crate) fn spawn_zip(&mut self, what: What) {
        if !self.can_start_operation() {
            return;
        }
        let i = self.add_job(what.clone(), Phase::Running);
        let job = &mut self.features.ops.jobs[i];
        job.started = Some(Instant::now());
        match &what {
            What::Compress { dest, .. } => job.changes.include(dest),
            What::Extract { archive, .. } => {
                job.changes.include(archive.parent().unwrap_or(archive));
            }
            _ => {}
        }
        let control = job.control.clone();
        self.launch_job_worker(i, WorkerKind::Archive, move |observer| {
            let mut send = |progress: &_| observer.progress(progress);
            let report = match &what {
                What::Compress {
                    sources,
                    dest,
                    pack,
                } => crate::zipjob::compress(sources, dest, pack, &control, &mut send),
                What::Extract { archive, .. } => {
                    crate::zipjob::extract(archive, &control, &mut send)
                }
                _ => Report {
                    errors: vec![worker::failure(
                        PathBuf::new(),
                        "An unsupported archive operation was requested.".into(),
                    )],
                    ..Report::default()
                },
            };
            Outcome::Finished(Box::new(report))
        });
    }

    /// Called from the preview dialog.
    pub(crate) fn approve_job(&mut self, id: u64) {
        if let Some(job) = self.features.ops.jobs.iter_mut().find(|j| j.id == id)
            && job.phase == Phase::Review
            && job.worker.is_none()
        {
            job.phase = Phase::Queued;
        }
        self.pump_queue();
        self.save_transfer_queue();
    }

    pub(crate) fn drop_job(&mut self, id: u64) {
        self.features.ops.dismiss_job(id);
        self.save_transfer_queue();
    }

    /// Restarts the transfers saved last time, in their order. Each is planned again; one that
    /// was interrupted skips the files it already copied.
    pub(crate) fn resume_saved(&mut self) {
        for t in std::mem::take(&mut self.features.ops.saved) {
            let Some(id) = self.plan_transfer(t.kind, t.sources.clone(), t.dest.clone(), None)
            else {
                self.features.ops.saved.push(t);
                continue;
            };
            if let Some(job) = self.features.ops.jobs.iter_mut().find(|j| j.id == id) {
                job.options.verify = t.verify;
                job.options.policy = if t.interrupted && t.policy == Policy::Ask {
                    Policy::SkipSame
                } else {
                    t.policy
                };
            }
        }
        self.save_transfer_queue();
    }

    /// Forgets one saved transfer, or all of them.
    pub(crate) fn discard_saved(&mut self, index: Option<usize>) {
        match index {
            Some(i) if i < self.features.ops.saved.len() => {
                self.features.ops.saved.remove(i);
            }
            _ => self.features.ops.saved.clear(),
        }
        self.save_transfer_queue();
    }

    /// Swaps a queued transfer with the previous (`up`) or next queued one: on a shared drive
    /// the earlier one runs first.
    pub(crate) fn move_queued(&mut self, id: u64, up: bool) {
        let jobs = &mut self.features.ops.jobs;
        let Some(i) = jobs.iter().position(|j| j.id == id) else {
            return;
        };
        let other = if up {
            jobs[..i].iter().rposition(|j| j.phase == Phase::Queued)
        } else {
            jobs[i + 1..]
                .iter()
                .position(|j| j.phase == Phase::Queued)
                .map(|k| i + 1 + k)
        };
        if let Some(k) = other {
            jobs.swap(i, k);
            self.save_transfer_queue();
        }
    }

    pub(crate) fn set_queue_held(&mut self, held: bool) {
        self.features.ops.held = held;
        self.pump_queue();
    }

    /// Starts queued transfers whose drives are free. Jobs on different drives run in parallel.
    pub(crate) fn pump_queue(&mut self) {
        if self.features.ops.quitting
            || self.features.ops.history_busy()
            || self.features.ops.persistence_pending()
            || self
                .work_status()
                .conflict_reason(Mutation::FileOperation)
                .is_some()
        {
            return;
        }
        let mut started = false;
        let mut i = 0;
        while i < self.features.ops.jobs.len() {
            if self.features.ops.jobs[i].phase != Phase::Queued
                || self.features.ops.jobs[i].worker.is_some()
                || (self.features.ops.held && !self.features.ops.jobs[i].forced)
            {
                i += 1;
                continue;
            }
            let vols = &self.features.ops.jobs[i].volumes;
            let busy =
                self.features.ops.jobs.iter().any(|j| {
                    j.phase == Phase::Running && j.volumes.iter().any(|v| vols.contains(v))
                });
            if !busy {
                let id = self.features.ops.jobs[i].id;
                if let Err(error) = self.prepare_transfer_start(i) {
                    self.notify(format!("The transfer has not started: {error}"));
                    return;
                }
                let steps = self.features.ops.jobs[i]
                    .plan
                    .as_mut()
                    .map(|p| std::mem::take(&mut p.steps))
                    .unwrap_or_default();
                self.spawn_execute(i, steps);
                started = true;
                if self.features.ops.jobs.get(i).is_none_or(|job| job.id != id) {
                    continue;
                }
            }
            i += 1;
        }
        // Runs every frame: only write when a transfer started.
        if started {
            self.save_transfer_queue();
        }
    }

    /// Lets a queued job start now, in parallel with whatever is using its drive.
    pub(crate) fn force_start(&mut self, id: u64) {
        if let Some(i) = self.features.ops.jobs.iter().position(|j| j.id == id)
            && self.features.ops.jobs[i].phase == Phase::Queued
        {
            self.features.ops.jobs[i].volumes.clear();
            self.features.ops.jobs[i].forced = true;
            self.pump_queue();
        }
    }

    // ---- owned worker completion --------------------------------------------------

    pub(crate) fn poll_job_workers(&mut self) {
        let mut changed = false;
        for i in (0..self.features.ops.jobs.len()).rev() {
            self.features.ops.jobs[i].poll_worker();
            if let Some(outcome) = self.features.ops.jobs[i].take_worker_outcome() {
                // Notices raised while handling it go to the window that started the job.
                let window = self.features.ops.jobs[i].window;
                self.windows.routing.working_for(window);
                self.job_outcome(i, outcome);
                self.windows.routing.working_for(None);
                changed = true;
            }
        }
        if changed {
            self.pump_queue();
            self.save_transfer_queue();
        }
    }

    fn job_outcome(&mut self, i: usize, outcome: Outcome) {
        let job = &mut self.features.ops.jobs[i];
        match outcome {
            Outcome::Planned(plan, volumes) => {
                if let What::Transfer { kind, .. } = &mut job.what {
                    *kind = plan.kind;
                }
                job.volumes = volumes;
                if job.control.is_cancelled() {
                    self.features.ops.jobs.remove(i);
                    self.finish_quit();
                    return;
                }
                job.progress.bytes_total = plan.bytes;
                let review = plan.needs_review();
                job.plan = Some(*plan);
                job.phase = if review { Phase::Review } else { Phase::Queued };
            }
            Outcome::NewFolderReady(path) => {
                if job.control.is_cancelled() {
                    self.features.ops.jobs.remove(i);
                    self.finish_quit();
                    return;
                }
                if let What::NewFolder { path: prepared, .. } = &mut job.what {
                    *prepared = Some(path.clone());
                }
                self.spawn_execute(i, vec![Step::MkDir(path)]);
            }
            Outcome::Cancelled => {
                self.features.ops.jobs.remove(i);
                self.finish_quit();
            }
            Outcome::Finished(report) => {
                let job = self.features.ops.jobs.remove(i);
                self.finish_job(job, *report);
            }
        }
    }

    fn finish_job(&mut self, mut job: Job, mut report: Report) {
        let history = job
            .history
            .take()
            .map(|pending| self.features.ops.journal.finish(pending, &report));
        if history.as_ref().is_some_and(|history| history.recovered) {
            report.warnings.push(worker::failure(
                PathBuf::new(),
                "The pending Undo or Redo entry was restored after history eviction. Its confirmed results have been retained.".into(),
            ));
        } else if job.what.is_history() && history.is_none() {
            report.errors.push(worker::failure(
                PathBuf::new(),
                "The operation's original history snapshot is missing. Confirmed inverses were retained, but automatic replay is blocked.".into(),
            ));
            report.irreversible = true;
            report.undoable = false;
            report.cancelled = true;
            report
                .uncertain_paths
                .extend(job.changes.paths().map(Path::to_path_buf));
        }
        let recycle_fallback = job.recycle_fallback_paths(&report);
        let recycled = job.recycled(&report);
        let wake = crate::ui::repaint::wake(&self.ctx);
        let duplicates_closed = self.features.dups.as_mut().is_some_and(|finder| {
            finder.confirm_recycled(&recycled, job.scan_origins.duplicates, &wake)
        });
        if duplicates_closed {
            self.features.dups = None;
        }
        let disk_usage_closed = self.features.disk_usage.as_mut().is_some_and(|usage| {
            usage.confirm_recycled(&recycled, job.scan_origins.disk_usage, &wake)
        });
        if disk_usage_closed {
            self.features.disk_usage = None;
        }
        job.changes.include_report(&report);
        self.folder_sizes_changed(&job.changes);
        // Tags follow moved and renamed items (and come back when a move is undone).
        if !self.features.tags.is_empty() {
            for step in report.undo.iter().rev() {
                match step {
                    Step::Move { src, dst, .. } => self.features.tags.moved(dst, src),
                    Step::MoveOwned { src, dst, .. } => self.features.tags.moved(dst, &src.path),
                    _ => {}
                }
            }
        }
        if let What::Extract { dest, .. } = &mut job.what {
            *dest = report.results.first().cloned();
        }
        let open_new_folder_for_rename = match &job.what {
            What::NewFolder {
                path: Some(path),
                directory,
                side,
                ..
            } if report.done > 0 && report.errors.is_empty() && !report.cancelled => {
                Some((*side, path.clone(), directory.clone()))
            }
            _ => None,
        };
        let retry_rename = match &job.what {
            What::Rename {
                src,
                dst,
                side,
                is_dir,
            } if report.done == 0 && (!report.errors.is_empty() || report.cancelled) => Some((
                *side,
                src.clone(),
                display_name(dst),
                *is_dir,
                src.parent().unwrap_or(src).to_path_buf(),
            )),
            _ => None,
        };
        let mut text = job.done_label();
        if !report.remaining.is_empty() {
            match &job.what {
                What::Undo { label, .. } => text = format!("Partially undid \"{label}\""),
                What::Redo { label, .. } => text = format!("Partially redid \"{label}\""),
                _ => {}
            }
        }
        let (history_changed, undo) = if let Some(history) = history {
            (true, history.undo)
        } else {
            let id = self.features.ops.journal.record(text.clone(), &report);
            (id.is_some(), id.filter(|_| report.undoable))
        };
        if (history_changed || self.features.ops.journal_error.is_some())
            && let Err(e) = self.save_operation_history()
        {
            self.notify(format!("Couldn't save the undo history: {e}"));
        }
        if report.cancelled {
            text = format!("Cancelled — {} done", report.done);
        } else if report.done == 0 && !report.errors.is_empty() {
            text = format!("{} failed", job.title());
        }
        if report.skipped > 0 {
            text.push_str(&format!(" ({} skipped)", report.skipped));
        }
        if !report.warnings.is_empty() {
            text.push_str(&format!(
                " ({} warning{})",
                report.warnings.len(),
                if report.warnings.len() == 1 { "" } else { "s" }
            ));
        }
        if duplicates_closed {
            text.push_str(". Duplicate scan closed because a scanned folder was recycled.");
        }
        if disk_usage_closed {
            text.push_str(". Disk usage closed because its scanned folder was recycled.");
        }
        let details: Vec<String> = report
            .errors
            .iter()
            .map(StepError::message)
            .chain(
                report
                    .warnings
                    .iter()
                    .map(|warning| format!("Warning: {}", warning.message())),
            )
            .collect();
        let failed = !report.errors.is_empty();
        let severity = if failed {
            Severity::Error
        } else if report.cancelled || report.skipped > 0 || !report.warnings.is_empty() {
            Severity::Warning
        } else {
            Severity::Success
        };
        self.features.activity.push(text.clone(), severity);
        if failed && self.features.activity.close_when_done {
            // Keep the window so the failure can be read instead of closing over it.
            self.features.activity.close_when_done = false;
            self.ctx.send_viewport_cmd_to(
                egui::ViewportId::ROOT,
                egui::ViewportCommand::Minimized(false),
            );
            self.notify("Close when done was cancelled because a file operation failed.");
        }
        self.features.ops.toast = Some(Toast {
            text,
            sticky: !details.is_empty(),
            details,
            undo,
            at: Instant::now(),
            window: job.window,
        });
        if let Some(sequence) = job
            .cut_clipboard
            .filter(|_| can_clear_cut_clipboard(&report))
            && let Err(error) = winops::clear_clipboard(sequence)
        {
            self.notify(format!(
                "The transfer finished, but its Cut clipboard couldn't be cleared: {error}"
            ));
        }
        self.refresh_changed_panes(&job.changes, &report.results);
        self.features.recycle_bin.stale = true;
        if let Some((side, path, parent)) = open_new_folder_for_rename
            && should_open_inline_rename(
                self.current(side).as_deref(),
                &parent,
                self.navigation.sides[side].rename.is_some(),
            )
        {
            self.navigation.sides[side].rename = Some(Rename {
                text: display_name(&path),
                path,
                focus: true,
                is_dir: true,
            });
        }
        if let Some((side, path, text, is_dir, parent)) = retry_rename
            && should_open_inline_rename(
                self.current(side).as_deref(),
                &parent,
                self.navigation.sides[side].rename.is_some(),
            )
        {
            self.navigation.sides[side].rename = Some(Rename {
                path,
                text,
                focus: true,
                is_dir,
            });
        }
        if self.features.ops.quitting
            && (!report.errors.is_empty()
                || !report.uncertain_trash.is_empty()
                || !report.uncertain_copy.is_empty()
                || !report.uncertain_paths.is_empty())
        {
            self.cancel_quit();
            self.notify("Closing paused because a file operation failed. Review its details before closing.");
        }
        if !recycle_fallback.is_empty() {
            self.features
                .ops
                .request_delete_confirmation(ConfirmDelete {
                    paths: recycle_fallback,
                    prompt: DeletePrompt::FailedRecycle,
                    entries: Vec::new(),
                });
        }
        self.finish_quit();
    }

    pub(crate) fn refresh_changed_panes(&mut self, changes: &Changes, results: &[PathBuf]) {
        self.services.column_cache.invalidate_related(changes);
        self.services.icons.invalidate_related(changes);
        self.services.tree.invalidate_related(changes);
        self.services.snippets.invalidate_related(changes);
        self.features.plugins.columns.invalidate_related(changes);
        for (side_index, side) in self.navigation.sides.iter_mut().enumerate() {
            let visible = side_index == 0 || self.navigation.split;
            let active = side.tabs.active_index();
            for (tab_index, tab) in side.tabs.iter_mut().enumerate() {
                if tab.pane.current().is_some_and(|path| changes.affects(path)) {
                    if tab.pane.is_results() && tab.search.files.is_some() {
                        // Search in files can't rerun cheaply: recheck only the changed hits.
                        let elapsed = match tab.pane.state() {
                            lucis_rover_core::pane::LoadState::Ready { elapsed, .. } => *elapsed,
                            _ => std::time::Duration::ZERO,
                        };
                        let entries = tab
                            .pane
                            .all_entries()
                            .iter()
                            .filter_map(|e| {
                                if changes.affects(&e.path) {
                                    lucis_rover_core::entry::Entry::from_path(&e.path).ok()
                                } else {
                                    Some(e.clone())
                                }
                            })
                            .collect();
                        tab.pane.show_results(entries, elapsed);
                    } else if tab.pane.is_results() {
                        tab.search.invalidate();
                    } else {
                        changes.refresh_pane(
                            &mut tab.pane,
                            results,
                            visible && tab_index == active,
                        );
                    }
                }
            }
        }
    }

    // ---- commands -------------------------------------------------------------------

    /// Delete key: recycle what can be recycled, and ask before permanently deleting anything else.
    pub(crate) fn trash_selected(&mut self, s: usize, permanent: bool) {
        let entries: Vec<_> = self.pane(s).selected_entries().cloned().collect();
        let paths: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
        if paths.is_empty() {
            self.notify("Select something to delete first.");
            return;
        }
        if permanent {
            if self.preferences.settings.confirm_permanent_delete {
                self.features
                    .ops
                    .request_delete_confirmation(ConfirmDelete {
                        paths,
                        prompt: DeletePrompt::Permanent,
                        entries,
                    });
            } else {
                self.start_permanent_delete(paths);
            }
            return;
        }

        let (recyclable, no_bin): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .partition(|path| WinPlatform.can_trash(path));
        if !recyclable.is_empty() && self.preferences.settings.confirm_delete {
            self.features
                .ops
                .request_delete_confirmation(ConfirmDelete {
                    paths: recyclable,
                    prompt: DeletePrompt::Recycle,
                    entries: entries.clone(),
                });
        } else if !recyclable.is_empty() {
            self.start_steps(
                What::Trash(recyclable.clone()),
                vec![Step::Trash(recyclable)],
                Policy::Skip,
            );
        }
        if !no_bin.is_empty() {
            self.features
                .ops
                .request_delete_confirmation(ConfirmDelete {
                    paths: no_bin,
                    prompt: DeletePrompt::NoBin,
                    entries,
                });
        }
    }

    fn start_permanent_delete(&mut self, paths: Vec<PathBuf>) {
        let steps = paths.iter().cloned().map(Step::Delete).collect();
        self.start_steps(What::Delete(paths), steps, Policy::Skip);
    }

    pub(crate) fn delete_confirmed(&mut self) {
        if let Some(reason) = self.mutation_reason(Mutation::FileOperation) {
            self.notify(reason);
            return;
        }
        let Some(confirm) = self.features.ops.confirm.take() else {
            return;
        };
        self.features.ops.show_next_delete_confirmation();
        if confirm.prompt == DeletePrompt::Recycle {
            self.start_steps(
                What::Trash(confirm.paths.clone()),
                vec![Step::Trash(confirm.paths)],
                Policy::Skip,
            );
        } else {
            self.start_permanent_delete(confirm.paths);
        }
    }

    /// Ctrl+C / Ctrl+X: puts the selection on the Windows clipboard (works with Explorer).
    pub(crate) fn clipboard_put(&mut self, s: usize, cut: bool) {
        let paths = self.selected_paths(s);
        if paths.is_empty() {
            self.notify("Select something to copy first.");
            return;
        }
        match winops::set_clipboard_files(&paths, cut) {
            Ok(()) => self.notify(format!(
                "{} {} — paste with Ctrl+V",
                if cut { "Cut" } else { "Copied" },
                items(&paths)
            )),
            Err(e) => self.notify(format!("Couldn't use the clipboard: {e}")),
        }
    }

    /// Ctrl+V: copies (or moves, after Cut) clipboard files into the current folder.
    pub(crate) fn paste(&mut self, s: usize) {
        let Some(dest) = self.current(s) else { return };
        match winops::clipboard_files() {
            Ok(Some(files)) if !files.paths.is_empty() => {
                let kind = if files.cut { Kind::Move } else { Kind::Copy };
                let cut_clipboard = files.cut.then_some(files.sequence);
                // Other apps may put 8.3 short names (C:\Users\SAIFUL~1) on the clipboard.
                let paths = files.paths.into_iter().map(crate::win::long_path).collect();
                self.start_transfer(Some(kind), paths, dest, cut_clipboard);
            }
            Ok(_) => self.notify("There are no files on the clipboard."),
            Err(error) => self.notify(format!("Couldn't read the clipboard: {error}")),
        }
    }

    /// Copy or move the selection to the folder shown in the other pane.
    pub(crate) fn send_to_other_side(&mut self, s: usize, kind: Kind) {
        if !self.navigation.split {
            self.notify("Open the second pane first (F3).");
            return;
        }
        let Some(dest) = self.current(1 - s) else {
            return;
        };
        let paths = self.selected_paths(s);
        self.start_transfer(Some(kind), paths, dest, None);
    }

    pub(crate) fn duplicate(&mut self, s: usize) {
        if let Some(dest) = self.current(s) {
            let paths = self.selected_paths(s);
            self.start_transfer(Some(Kind::Copy), paths, dest, None);
        }
    }

    /// Links to the selection next to it ("name - Link"), or with `paste`, links in the current
    /// folder to the files on the clipboard (same names).
    pub(crate) fn make_links(&mut self, s: usize, kind: LinkKind, paste: bool) {
        let Some(folder) = self.current(s) else {
            return;
        };
        let targets: Vec<PathBuf> = if paste {
            match winops::clipboard_files() {
                Ok(Some(files)) if !files.paths.is_empty() => {
                    files.paths.into_iter().map(crate::win::long_path).collect()
                }
                Ok(_) => {
                    self.notify("Copy the files or folders to link to first.");
                    return;
                }
                Err(error) => {
                    self.notify(format!("Couldn't read the clipboard: {error}"));
                    return;
                }
            }
        } else {
            self.selected_paths(s)
        };
        let platform = WinPlatform;
        let mut steps = Vec::new();
        let mut refused = Vec::new();
        for target in targets {
            let is_dir = lucis_rover_ops::osfs::metadata(&target).is_ok_and(|m| m.is_dir());
            let why_not = match kind {
                LinkKind::Hard if is_dir => Some("hard links can only be made to files"),
                LinkKind::Hard if platform.volume_id(&target) != platform.volume_id(&folder) => {
                    Some("a hard link must be on the same drive as its file")
                }
                LinkKind::Junction if !is_dir => Some("junctions can only point to folders"),
                _ => None,
            };
            if let Some(why) = why_not {
                refused.push(format!("{}: {why}", display_name(&target)));
                continue;
            }
            let name = display_name(&target);
            let name = if paste {
                name
            } else {
                let (stem, ext) = lucis_rover_ops::names::split_ext(&name, is_dir);
                format!("{stem} - Link{ext}")
            };
            let free = folder.join(&name);
            let link = if lucis_rover_ops::osfs::symlink_metadata(&free).is_err() {
                free
            } else {
                unique_path(&folder, &name, is_dir, UniqueStyle::Numbered)
            };
            steps.push(Step::MakeLink { target, link, kind });
        }
        if !refused.is_empty() {
            self.notify(refused.join("\n"));
        }
        if steps.is_empty() {
            if refused.is_empty() {
                self.notify("Select the items to link to first.");
            }
            return;
        }
        self.start_steps(
            What::Links {
                kind,
                count: steps.len(),
                folder,
            },
            steps,
            Policy::Skip,
        );
    }

    /// Files dropped from Explorer: same drive moves, another drive copies (as in Explorer).
    /// Hold Ctrl to always copy, Shift to always move.
    pub(crate) fn handle_drops(&mut self, ctx: &egui::Context) {
        let (files, pos, m) = ctx.input(|i| {
            (
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .collect::<Vec<_>>(),
                i.pointer.latest_pos(),
                i.modifiers,
            )
        });
        if files.is_empty() || self.dropped_on_basket(pos, &files) {
            return;
        }
        // The folder, tab or breadcrumb under the pointer, as found while the files hovered.
        if let Some(dest) = self.navigation.drop_hover.clone() {
            if crate::basket::is_drop_target(&dest) {
                self.add_to_basket(files);
                return;
            }
            let kind = crate::dragdrop::effect(&files, &dest, m);
            let from = files
                .first()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf);
            let drag = crate::dragdrop::ItemDrag {
                paths: files,
                from,
                window: self.ctx.viewport_id(),
                keys: egui::Modifiers::NONE,
            };
            match crate::dragdrop::refuse(&drag, &dest, kind) {
                Some("") => {}
                Some(why) => self.notify(why),
                None => {
                    self.start_transfer(Some(kind), drag.paths, dest, None);
                }
            }
            return;
        }
        let s = pos
            .and_then(|p| {
                (0..2).find(|&s| {
                    (self.navigation.split || s == 0) && self.navigation.sides[s].rect.contains(p)
                })
            })
            .unwrap_or(self.navigation.active);
        let Some(dest) = self.current(s) else { return };
        let kind = if m.ctrl {
            Some(Kind::Copy)
        } else if m.shift {
            Some(Kind::Move)
        } else {
            None
        };
        self.navigation.active = s;
        self.start_transfer(kind, files, dest, None);
    }

    pub(crate) fn new_folder(&mut self, s: usize) {
        if !self.can_start_operation() {
            return;
        }
        let Some(dir) = self.current(s) else { return };
        let i = self.add_job(
            What::NewFolder {
                directory: dir.clone(),
                path: None,
                side: s,
            },
            Phase::Planning,
        );
        let control = self.features.ops.jobs[i].control.clone();
        self.launch_job_worker(i, WorkerKind::NewFolder, move |_| {
            if control.is_cancelled() {
                return Outcome::Cancelled;
            }
            let plain = dir.join("New folder");
            let path = if lucis_rover_ops::osfs::symlink_metadata(&plain).is_err() {
                plain
            } else {
                unique_path(&dir, "New folder", true, UniqueStyle::Numbered)
            };
            if control.is_cancelled() {
                Outcome::Cancelled
            } else {
                Outcome::NewFolderReady(path)
            }
        });
    }

    /// F2: edit the name of the item under the cursor (or the first selected one).
    pub(crate) fn begin_rename(&mut self, s: usize) {
        let pane = self.pane(s);
        let entry = pane
            .cursor_entry()
            .filter(|e| pane.selected_entries().any(|x| x.path == e.path))
            .or_else(|| pane.selected_entries().next());
        if pane.selected_entries().nth(1).is_some() {
            self.open_batch_rename(s);
            return;
        }
        let Some(e) = entry else {
            self.notify("Select something to rename first.");
            return;
        };
        self.navigation.sides[s].rename = Some(Rename {
            path: e.path.clone(),
            text: e.display_name.clone(),
            focus: true,
            is_dir: e.is_dir,
        });
    }

    /// Applies an inline rename. Returns false to keep the field open (invalid name, clash).
    pub(crate) fn commit_rename(&mut self, s: usize) -> bool {
        let Some(r) = self.navigation.sides[s].rename.take() else {
            return true;
        };
        let old = display_name(&r.path);
        // Surrounding whitespace is almost always a typo; trailing dots are kept on purpose.
        let new = r.text.trim().to_owned();
        if new == old || new.is_empty() {
            return true;
        }
        let keep = |app: &mut App, msg: String, r: Rename| {
            app.notify(msg);
            app.navigation.sides[s].rename = Some(Rename { focus: true, ..r });
            false
        };
        if let Some(reason) = invalid_name_reason(&new) {
            return keep(self, reason.to_owned(), r);
        }
        if let Some(warning) = special_name_warning(&new) {
            self.notify(warning.to_owned());
        }
        let Some(parent) = r.path.parent() else {
            return true;
        };
        let dst = parent.join(&new);
        // Exact native comparison: a case-only change ("a.txt" -> "A.txt") is a real rename.
        if dst.as_os_str() == r.path.as_os_str() {
            return true;
        }
        self.start_steps(
            What::Rename {
                src: r.path.clone(),
                dst: dst.clone(),
                side: s,
                is_dir: r.is_dir,
            },
            vec![Step::Move {
                src: r.path,
                dst,
                size: 0,
            }],
            Policy::Skip,
        );
        true
    }

    /// Ctrl+Z: reverses the most recent operation that hasn't been undone.
    pub(crate) fn undo_last(&mut self) {
        if !self.can_start_history() {
            return;
        }
        match self.features.ops.journal.entries.iter().rev().find(|e| !e.undone) {
            None => self.notify("Nothing to undo."),
            Some(e) if !e.undoable => self.notify(format!(
                "\"{}\" can't be undone because items were deleted permanently or its effects couldn't be confirmed.",
                e.label
            )),
            Some(e) => {
                let id = e.id;
                self.undo_entry(id);
            }
        }
    }

    pub(crate) fn undo_entry(&mut self, id: u64) {
        if !self.can_start_history() {
            return;
        }
        let Some(pending) = self.features.ops.journal.prepare_undo(id) else {
            let reason = self
                .features
                .ops
                .journal
                .replay_block_reason(Direction::Undo)
                .unwrap_or("Undo the newer operations first.");
            self.notify(reason);
            return;
        };
        self.start_history(pending);
    }

    /// Ctrl+Y: puts back the operation most recently undone.
    pub(crate) fn redo_last(&mut self) {
        if !self.can_start_history() {
            return;
        }
        let Some(pending) = self.features.ops.journal.prepare_redo() else {
            let reason = self
                .features
                .ops
                .journal
                .replay_block_reason(Direction::Redo)
                .unwrap_or("Nothing to redo.");
            self.notify(reason);
            return;
        };
        self.start_history(pending);
    }
}

/// Copies through Windows' WSL file sharing get default Linux permissions, so an executable script
/// loses its execute bit and a private key becomes readable by others. When sources and copies are
/// in WSL distributions (one or two), the sources' permissions are copied onto the copies inside
/// Linux afterwards. A failure is a warning: the copy itself succeeded.
fn keep_linux_modes(sources: &[PathBuf], report: &mut Report, control: &exec::Control) {
    if report.cancelled || report.results.is_empty() {
        return;
    }
    let Some(copy) = crate::wsl::linux_copy_pairs(sources, &report.results) else {
        return;
    };
    let token = control.cancel_token();
    if let Err(error) = crate::wsl::copy_linux_modes(&copy, token.flag()) {
        report.warnings.push(worker::failure(
            report.results[0].clone(),
            format!("{error} The copies have default Linux permissions."),
        ));
    }
}
