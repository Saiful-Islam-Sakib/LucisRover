//! File operations in the background: planning, a transfer queue that runs one job per drive at a
//! time, questions to the user (name clashes, errors), results, and the undo journal.
//! The dialogs and the transfer panel are drawn in `view.rs`.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eframe::egui;
use lucis_rover_ops::{
    exec::{self, Observer, Policy, Report, StepError},
    journal::{Direction, Pending},
    names::{UniqueStyle, invalid_name_reason, same_path, special_name_warning, unique_path},
    plan::{self, Kind, display_name},
    platform::Platform,
    step::{LinkKind, Step},
};

use crate::{
    app::App,
    services::operation_changes::Changes,
    winops::{self, WinPlatform},
};

use super::{
    state::*,
    worker::{self, ChannelObserver, Kind as WorkerKind, Outcome},
};

impl App {
    pub(crate) fn poll_program_requests(&mut self) -> Vec<String> {
        let mut update = self.ops.programs.poll();
        if update.failed && (self.ops.quitting || self.ops.confirm_quit) {
            self.cancel_quit();
        }
        if let Some(request) = update.completed {
            let close_requested = self.ctx.input(|input| input.viewport().close_requested());
            match self.ops.retry_after_programs(&request, close_requested) {
                Ok(true) => {
                    if let Err(error) = self.ops.programs.dismiss() {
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
            .ops
            .programs
            .review(request, &crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(super) fn confirm_programs(&mut self, force: bool) {
        let guard = self
            .cloud
            .ensure_programs_can_close(self.ops.programs.process_ids())
            .and_then(|()| {
                if self.props.is_editing()
                    || self.storage.actions_running()
                    || self.network.connections_running()
                    || self.plugins.actions_running()
                    || self.components.installing()
                    || self.cloud.configuration_running()
                    || self.file_diff_saving()
                    || self.drive_health.administrator_running()
                    || self.updater.is_busy()
                {
                    Err("Wait for other accepted changes before closing Windows programs.".into())
                } else {
                    Ok(())
                }
            });
        if let Err(error) = guard {
            self.ops.programs.reject(error.clone());
            self.notify(error);
            return;
        }
        if let Err(error) = self
            .ops
            .programs
            .confirm(force, &crate::ui::repaint::wake(&self.ctx))
        {
            self.ops.programs.reject(error.clone());
            self.notify(error);
        }
    }

    // ---- starting jobs ------------------------------------------------------------

    fn save_transfer_queue(&mut self) -> bool {
        match self.ops.save_queue() {
            Ok(()) => true,
            Err(error) => {
                self.notify(format!("Couldn't save the unfinished transfers: {error}"));
                false
            }
        }
    }

    fn can_start_operation(&mut self) -> bool {
        if let Some(reason) = self
            .ops
            .mutation_block_reason()
            .or_else(|| {
                self.props.is_editing().then_some(
                "Wait for the Properties change to finish before starting another file operation.",
            )
            })
            .or_else(|| {
                self.storage.changing_storage().then_some(
                    "Wait for the storage change to finish before starting another file operation.",
                )
            })
            .or_else(|| self.network.connections_running().then_some(
                "Wait for the network connection request to finish before starting another file operation."
            ))
            .or_else(|| self.plugins.actions_running().then_some(
                "Wait for the plugin action to finish before starting another file operation."
            ))
            .or_else(|| self.components.installing().then_some(
                "Wait for component installation to finish before starting another file operation."
            ))
            .or_else(|| self.cloud.configuration_running().then_some(
                "Wait for the cloud configuration request to finish before starting another file operation."
            ))
        {
            self.notify(reason);
            false
        } else {
            true
        }
    }

    fn can_start_history(&mut self) -> bool {
        if let Some(reason) = self
            .ops
            .history_block_reason()
            .or_else(|| {
                self.props
                    .is_editing()
                    .then_some("Wait for the Properties change to finish before Undo or Redo.")
            })
            .or_else(|| {
                self.storage
                    .changing_storage()
                    .then_some("Wait for the storage change to finish before Undo or Redo.")
            })
            .or_else(|| {
                self.network.connections_running().then_some(
                    "Wait for the network connection request to finish before Undo or Redo.",
                )
            })
            .or_else(|| {
                self.plugins
                    .actions_running()
                    .then_some("Wait for the plugin action to finish before Undo or Redo.")
            })
            .or_else(|| {
                self.components
                    .installing()
                    .then_some("Wait for component installation to finish before Undo or Redo.")
            })
            .or_else(|| {
                self.cloud.configuration_running().then_some(
                    "Wait for the cloud configuration request to finish before Undo or Redo.",
                )
            })
        {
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
        match self.ops.jobs[i].start_worker(kind, &wake, work) {
            Ok(()) => true,
            Err(StartError::Active) => {
                self.notify("The current operation worker has not finished yet.");
                false
            }
            Err(StartError::Spawn(error)) => {
                let job = self.ops.jobs.remove(i);
                let report = job.failed_to_start(error, &self.ops.journal);
                if matches!(kind, WorkerKind::Execution)
                    && let Some(mut transfer) = job.unfinished_transfer()
                {
                    transfer.interrupted = false;
                    self.ops.saved.push(transfer);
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
        self.ops.next_job += 1;
        let mut job = Job::new(self.ops.next_job, what, phase);
        if matches!(&job.what, What::Trash(_)) {
            job.scan_origins = ScanOrigins {
                duplicates: self.dups.as_ref().and_then(|finder| finder.snapshot()),
                disk_usage: self.disk_usage.as_ref().and_then(|usage| usage.snapshot()),
            };
        }
        self.ops.jobs.push(job);
        self.ops.jobs.len() - 1
    }

    /// Copies or moves `sources` into `dest`. `kind: None` decides like Explorer's drag and drop:
    /// move on the same drive, copy to another drive.
    pub(crate) fn start_transfer(
        &mut self,
        kind: Option<Kind>,
        sources: Vec<PathBuf>,
        dest: PathBuf,
        from_cut: bool,
    ) -> Option<u64> {
        let id = self.plan_transfer(kind, sources, dest, from_cut);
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
        from_cut: bool,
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
        let job = &mut self.ops.jobs[i];
        job.from_cut = from_cut;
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
        self.ops.jobs[i].options.policy = policy;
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
        self.ops.jobs[i].history = Some(pending);
        self.ops.jobs[i].options.policy = Policy::KeepBoth;
        self.ops.toast = None;
        self.spawn_execute(i, steps);
    }

    fn spawn_execute(&mut self, i: usize, steps: Vec<Step>) {
        if self.ops.jobs[i].worker.is_some() {
            self.notify("The current operation worker has not finished yet.");
            return;
        }
        let job = &mut self.ops.jobs[i];
        job.changes = Changes::from_steps(&steps);
        job.phase = Phase::Running;
        job.started = Some(Instant::now());
        let (control, options) = (job.control.clone(), job.options);
        self.launch_job_worker(i, WorkerKind::Execution, move |observer| {
            let report = exec::execute(steps, &WinPlatform, options, &control, observer);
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
        let job = &mut self.ops.jobs[i];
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
        if let Some(job) = self.ops.jobs.iter_mut().find(|j| j.id == id)
            && job.phase == Phase::Review
            && job.worker.is_none()
        {
            job.phase = Phase::Queued;
        }
        self.pump_queue();
        self.save_transfer_queue();
    }

    pub(crate) fn drop_job(&mut self, id: u64) {
        self.ops.dismiss_job(id);
        self.save_transfer_queue();
    }

    /// Restarts the transfers saved last time, in their order. Each is planned again; one that
    /// was interrupted skips the files it already copied.
    pub(crate) fn resume_saved(&mut self) {
        for t in std::mem::take(&mut self.ops.saved) {
            let Some(id) = self.plan_transfer(t.kind, t.sources.clone(), t.dest.clone(), false)
            else {
                self.ops.saved.push(t);
                continue;
            };
            if let Some(job) = self.ops.jobs.iter_mut().find(|j| j.id == id) {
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
            Some(i) if i < self.ops.saved.len() => {
                self.ops.saved.remove(i);
            }
            _ => self.ops.saved.clear(),
        }
        self.save_transfer_queue();
    }

    /// Swaps a queued transfer with the previous (`up`) or next queued one: on a shared drive
    /// the earlier one runs first.
    pub(crate) fn move_queued(&mut self, id: u64, up: bool) {
        let jobs = &mut self.ops.jobs;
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
        self.ops.held = held;
        self.pump_queue();
    }

    /// Starts queued transfers whose drives are free. Jobs on different drives run in parallel.
    pub(crate) fn pump_queue(&mut self) {
        if self.ops.quitting
            || self.ops.history_busy()
            || self.props.is_editing()
            || self.storage.changing_storage()
            || self.network.connections_running()
            || self.plugins.actions_running()
            || self.components.installing()
            || self.cloud.configuration_running()
        {
            return;
        }
        let mut started = false;
        let mut i = 0;
        while i < self.ops.jobs.len() {
            if self.ops.jobs[i].phase != Phase::Queued
                || self.ops.jobs[i].worker.is_some()
                || (self.ops.held && !self.ops.jobs[i].forced)
            {
                i += 1;
                continue;
            }
            let vols = &self.ops.jobs[i].volumes;
            let busy =
                self.ops.jobs.iter().any(|j| {
                    j.phase == Phase::Running && j.volumes.iter().any(|v| vols.contains(v))
                });
            if !busy {
                let id = self.ops.jobs[i].id;
                let steps = self.ops.jobs[i]
                    .plan
                    .as_mut()
                    .map(|p| std::mem::take(&mut p.steps))
                    .unwrap_or_default();
                self.spawn_execute(i, steps);
                started = true;
                if self.ops.jobs.get(i).is_none_or(|job| job.id != id) {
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
        if let Some(i) = self.ops.jobs.iter().position(|j| j.id == id)
            && self.ops.jobs[i].phase == Phase::Queued
        {
            self.ops.jobs[i].volumes.clear();
            self.ops.jobs[i].forced = true;
            self.pump_queue();
        }
    }

    // ---- owned worker completion --------------------------------------------------

    pub(crate) fn poll_job_workers(&mut self) {
        let mut changed = false;
        for i in (0..self.ops.jobs.len()).rev() {
            self.ops.jobs[i].poll_worker();
            if let Some(outcome) = self.ops.jobs[i].take_worker_outcome() {
                self.job_outcome(i, outcome);
                changed = true;
            }
        }
        if changed {
            self.pump_queue();
            self.save_transfer_queue();
        }
    }

    fn job_outcome(&mut self, i: usize, outcome: Outcome) {
        let job = &mut self.ops.jobs[i];
        match outcome {
            Outcome::Planned(plan, volumes) => {
                if let What::Transfer { kind, .. } = &mut job.what {
                    *kind = plan.kind;
                }
                job.volumes = volumes;
                if job.control.is_cancelled() {
                    self.ops.jobs.remove(i);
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
                    self.ops.jobs.remove(i);
                    self.finish_quit();
                    return;
                }
                if let What::NewFolder { path: prepared, .. } = &mut job.what {
                    *prepared = Some(path.clone());
                }
                self.spawn_execute(i, vec![Step::MkDir(path)]);
            }
            Outcome::Cancelled => {
                self.ops.jobs.remove(i);
                self.finish_quit();
            }
            Outcome::Finished(report) => {
                let job = self.ops.jobs.remove(i);
                self.finish_job(job, *report);
            }
        }
    }

    fn finish_job(&mut self, mut job: Job, mut report: Report) {
        let history = job
            .history
            .take()
            .map(|pending| self.ops.journal.finish(pending, &report));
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
        let recycled = job.recycled(&report);
        let wake = crate::ui::repaint::wake(&self.ctx);
        let duplicates_closed = self.dups.as_mut().is_some_and(|finder| {
            finder.confirm_recycled(&recycled, job.scan_origins.duplicates, &wake)
        });
        if duplicates_closed {
            self.dups = None;
        }
        let disk_usage_closed = self.disk_usage.as_mut().is_some_and(|usage| {
            usage.confirm_recycled(&recycled, job.scan_origins.disk_usage, &wake)
        });
        if disk_usage_closed {
            self.disk_usage = None;
        }
        job.changes.include_report(&report);
        self.folder_sizes_changed(&job.changes);
        // Tags follow moved and renamed items (and come back when a move is undone).
        if !self.tags.is_empty() {
            for step in report.undo.iter().rev() {
                match step {
                    Step::Move { src, dst, .. } => self.tags.moved(dst, src),
                    Step::MoveOwned { src, dst, .. } => self.tags.moved(dst, &src.path),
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
            let id = self.ops.journal.record(text.clone(), &report);
            (id.is_some(), id.filter(|_| report.undoable))
        };
        if (history_changed || self.ops.journal_error.is_some())
            && let Err(e) = self.ops.save_journal()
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
        self.ops.toast = Some(Toast {
            text,
            sticky: !details.is_empty(),
            details,
            undo,
            at: Instant::now(),
        });
        if job.from_cut && report.errors.is_empty() && !report.cancelled {
            winops::clear_clipboard();
        }
        self.refresh_changed_panes(&job.changes, &report.results);
        if let Some((side, path, parent)) = open_new_folder_for_rename
            && should_open_inline_rename(
                self.current(side).as_deref(),
                &parent,
                self.sides[side].rename.is_some(),
            )
        {
            self.sides[side].rename = Some(Rename {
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
                self.sides[side].rename.is_some(),
            )
        {
            self.sides[side].rename = Some(Rename {
                path,
                text,
                focus: true,
                is_dir,
            });
        }
        if self.ops.quitting
            && (!report.errors.is_empty()
                || !report.uncertain_trash.is_empty()
                || !report.uncertain_copy.is_empty()
                || !report.uncertain_paths.is_empty())
        {
            self.cancel_quit();
            self.notify("Closing paused because a file operation failed. Review its details before closing.");
        }
        self.finish_quit();
    }

    pub(crate) fn refresh_changed_panes(&mut self, changes: &Changes, results: &[PathBuf]) {
        self.column_cache.invalidate_related(changes);
        self.icons.invalidate_related(changes);
        self.tree.invalidate_related(changes);
        self.snippets.invalidate_related(changes);
        self.plugins.columns.invalidate_related(changes);
        for (side_index, side) in self.sides.iter_mut().enumerate() {
            let visible = side_index == 0 || self.split;
            let active = side.tabs.active_index();
            for (tab_index, tab) in side.tabs.iter_mut().enumerate() {
                if tab.pane.current().is_some_and(|path| changes.affects(path)) {
                    if tab.pane.is_results() {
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

    /// Delete key: to the Recycle Bin, or confirm a permanent delete where there is none.
    pub(crate) fn trash_selected(&mut self, s: usize, permanent: bool) {
        let paths = self.selected_paths(s);
        if paths.is_empty() {
            self.notify("Select something to delete first.");
            return;
        }
        if permanent || !paths.iter().all(|p| WinPlatform.can_trash(p)) {
            self.ops.confirm = Some(ConfirmDelete {
                paths,
                no_bin: !permanent,
                recycle: false,
            });
            return;
        }
        if self.settings.confirm_delete {
            self.ops.confirm = Some(ConfirmDelete {
                paths,
                no_bin: false,
                recycle: true,
            });
            return;
        }
        self.start_steps(
            What::Trash(paths.clone()),
            vec![Step::Trash(paths)],
            Policy::Skip,
        );
    }

    pub(crate) fn delete_confirmed(&mut self) {
        if let Some(c) = self.ops.confirm.take() {
            if c.recycle {
                self.start_steps(
                    What::Trash(c.paths.clone()),
                    vec![Step::Trash(c.paths)],
                    Policy::Skip,
                );
                return;
            }
            let steps = c.paths.iter().cloned().map(Step::Delete).collect();
            self.start_steps(What::Delete(c.paths), steps, Policy::Skip);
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
            Some((paths, cut)) if !paths.is_empty() => {
                let kind = if cut { Kind::Move } else { Kind::Copy };
                // Other apps may put 8.3 short names (C:\Users\SAIFUL~1) on the clipboard.
                let paths = paths.into_iter().map(crate::win::long_path).collect();
                self.start_transfer(Some(kind), paths, dest, cut);
            }
            _ => self.notify("There are no files on the clipboard."),
        }
    }

    /// Copy or move the selection to the folder shown in the other pane.
    pub(crate) fn send_to_other_side(&mut self, s: usize, kind: Kind) {
        if !self.split {
            self.notify("Open the second pane first (F3).");
            return;
        }
        let Some(dest) = self.current(1 - s) else {
            return;
        };
        let paths = self.selected_paths(s);
        self.start_transfer(Some(kind), paths, dest, false);
    }

    pub(crate) fn duplicate(&mut self, s: usize) {
        if let Some(dest) = self.current(s) {
            let paths = self.selected_paths(s);
            self.start_transfer(Some(Kind::Copy), paths, dest, false);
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
                Some((paths, _)) if !paths.is_empty() => {
                    paths.into_iter().map(crate::win::long_path).collect()
                }
                _ => {
                    self.notify("Copy the files or folders to link to first.");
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
        if let Some(dest) = self.drop_hover.clone() {
            if crate::basket::is_drop_target(&dest) {
                self.add_to_basket(files);
                return;
            }
            let kind = crate::dragdrop::effect(&files, &dest, m);
            let from = files
                .first()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf);
            let drag = crate::dragdrop::ItemDrag { paths: files, from };
            match crate::dragdrop::refuse(&drag, &dest, kind) {
                Some("") => {}
                Some(why) => self.notify(why),
                None => {
                    self.start_transfer(Some(kind), drag.paths, dest, false);
                }
            }
            return;
        }
        let s = pos
            .and_then(|p| {
                (0..2).find(|&s| (self.split || s == 0) && self.sides[s].rect.contains(p))
            })
            .unwrap_or(self.active);
        let Some(dest) = self.current(s) else { return };
        let kind = if m.ctrl {
            Some(Kind::Copy)
        } else if m.shift {
            Some(Kind::Move)
        } else {
            None
        };
        self.active = s;
        self.start_transfer(kind, files, dest, false);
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
        let control = self.ops.jobs[i].control.clone();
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
        self.sides[s].rename = Some(Rename {
            path: e.path.clone(),
            text: e.display_name.clone(),
            focus: true,
            is_dir: e.is_dir,
        });
    }

    /// Applies an inline rename. Returns false to keep the field open (invalid name, clash).
    pub(crate) fn commit_rename(&mut self, s: usize) -> bool {
        let Some(r) = self.sides[s].rename.take() else {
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
            app.sides[s].rename = Some(Rename { focus: true, ..r });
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
        if same_path(&dst, &r.path) {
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
        match self.ops.journal.entries.iter().rev().find(|e| !e.undone) {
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
        let Some(pending) = self.ops.journal.prepare_undo(id) else {
            self.notify("Undo the newer operations first.");
            return;
        };
        self.start_history(pending);
    }

    /// Ctrl+Y: puts back the operation most recently undone.
    pub(crate) fn redo_last(&mut self) {
        if !self.can_start_history() {
            return;
        }
        let Some(pending) = self.ops.journal.prepare_redo() else {
            self.notify("Nothing to redo.");
            return;
        };
        self.start_history(pending);
    }

    /// Keep every close request gated until mutations finish and their results are applied.
    pub(crate) fn check_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.ops.programs.block_new();
            self.archive.block_openings();
            self.props.block_edits();
            self.external_launches.block_new();
            self.shell.block_new();
            self.drive_health.block_new();
            self.storage.block_actions();
            self.network.close_reads();
            self.network.block_connections();
            self.plugins.columns.close();
            self.plugins.block_actions();
            self.components.begin_shutdown();
            self.updater.begin_shutdown();
            self.block_terminal();
            self.cloud.block_configuration();
            if let Err(error) = self.save_linux_mounts() {
                self.notify(error);
            }
            let finishing = self.file_diff_saving()
                || self.archive.opening()
                || self.props.is_editing()
                || self.external_launches.is_busy()
                || self.shell.is_busy()
                || self.drive_health.administrator_running()
                || self.storage.actions_running()
                || self.storage.persistence_pending()
                || self.cloud.persistence_pending()
                || self.cloud.configuration_running()
                || self.cloud.mounts_running()
                || self.network.connections_running()
                || self.plugins.actions_running()
                || self.components.installing()
                || self.updater.is_busy()
                || self.terminal_busy();
            let unsaved = self.file_diff_dirty();
            if self.ops.gate_close(finishing, unsaved) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if self.index.is_busy()
                || self.content.is_busy()
                || self.shell.is_running()
                || self.storage.inventory_running()
                || self.drive_health.native_running()
                || self.network.reads_running()
                || self.plugins.columns.is_busy()
                || self.plugins.discovery_running()
                || self.components.reads_running()
                || self.cloud.tools_running()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.quit_cancelling_jobs();
            }
        }
    }

    /// Closes the app, stopping transfers. Unfinished ones stay in `queue.json` for next time.
    pub(crate) fn quit_cancelling_jobs(&mut self) {
        self.ops.programs.block_new();
        self.archive.block_openings();
        self.props.block_edits();
        self.external_launches.block_new();
        self.shell.block_new();
        self.drive_health.block_new();
        self.storage.block_actions();
        self.network.block_connections();
        self.plugins.columns.close();
        self.plugins.block_actions();
        self.components.begin_shutdown();
        self.updater.begin_shutdown();
        self.block_terminal();
        self.cloud.block_configuration();
        if let Err(error) = self.save_linux_mounts() {
            self.ops.confirm_quit = true;
            self.notify(format!(
                "Closing paused because Linux mount state couldn't be saved: {error}"
            ));
            return;
        }
        if !self.cloud.snapshot_recovery_applying()
            && let Err(error) = self.cloud.retry_persistence()
        {
            self.ops.confirm_quit = true;
            self.notify(format!(
                "Closing paused because cloud connections couldn't be saved: {error}"
            ));
            return;
        }
        if let Err(error) = self.ops.begin_quit() {
            self.ops.confirm_quit = true;
            self.notify(format!(
                "Closing paused because operation data couldn't be saved: {error}"
            ));
            return;
        }
        self.ops.programs.shutdown();
        self.stop_terminal();
        self.archive.cancel_openings();
        self.storage.close_inventory();
        self.drive_health.cancel_reads();
        self.network.close_reads();
        if let Err(error) = self.shell.shutdown() {
            self.cancel_quit();
            self.notify(format!("Closing paused: {error}"));
            return;
        }
        self.finish_quit();
    }

    pub(crate) fn cancel_quit(&mut self) {
        self.ops.cancel_closing();
        self.ops.programs.keep_running();
        self.archive.keep_running();
        self.props.keep_running();
        self.external_launches.keep_running();
        self.network.resume_connections();
        self.plugins.columns.keep_running();
        self.plugins.resume_actions();
        self.components.keep_running();
        self.updater.keep_running();
        self.resume_terminal();
        self.cloud.resume_configuration();
        if let Err(error) = self
            .plugins
            .resume_discovery(&crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
        self.resume_network_reads();
        self.shell.keep_running();
        self.storage.resume_actions();
        if self.storage.resume_inventory() {
            self.load_storage();
        }
        if self.drive_health.resume_reads()
            && let Err(error) = self
                .drive_health
                .reload_native(&crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
        self.restart_on_exit = false;
    }

    pub(crate) fn finish_quit(&mut self) {
        let finishing = self.file_diff_saving()
            || self.archive.opening()
            || self.props.is_editing()
            || self.external_launches.is_busy()
            || self.shell.is_busy()
            || self.drive_health.administrator_running()
            || self.storage.actions_running()
            || self.network.connections_running()
            || self.plugins.actions_running()
            || self.components.installing()
            || self.cloud.configuration_running()
            || self.updater.is_busy()
            || self.terminal_busy();
        if self.ops.quitting
            && !self.ops.busy()
            && !finishing
            && !self.ops.persistence_pending()
            && !self.storage.persistence_pending()
            && !self.cloud.persistence_pending()
        {
            self.cloud.stop_mounts();
        }
        let finishing = finishing || self.cloud.mounts_running();
        if self.ops.quitting && (self.ops.busy() || finishing) {
            self.ops.confirm_quit = true;
            return;
        }
        if self.ops.quitting
            && !self.ops.busy()
            && !finishing
            && (self.ops.persistence_pending()
                || self.storage.persistence_pending()
                || self.cloud.persistence_pending())
        {
            self.ops.confirm_quit = true;
            return;
        }
        if !self.ops.quit_ready(finishing) {
            return;
        }
        self.index.shutdown();
        self.content.shutdown();
        let inventory = self.storage.inventory_running();
        let health = self.drive_health.native_running();
        let network = self.network.reads_running();
        let plugin_columns = self.plugins.columns.is_busy();
        let plugin_discovery = self.plugins.discovery_running();
        let component_reads = self.components.reads_running();
        let cloud_reads = self.cloud.tools_running();
        if self.index.is_busy()
            || self.content.is_busy()
            || self.shell.is_running()
            || inventory
            || health
            || network
            || plugin_columns
            || plugin_discovery
            || component_reads
            || cloud_reads
        {
            self.ops.confirm_quit |= inventory
                || health
                || network
                || plugin_columns
                || plugin_discovery
                || component_reads
                || cloud_reads;
            self.ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        if self.file_diff_dirty() {
            self.cancel_quit();
            self.notify("Closing paused because the file comparison still has unsaved changes.");
        } else {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
