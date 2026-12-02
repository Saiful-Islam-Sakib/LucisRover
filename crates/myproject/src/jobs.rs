//! File operations in the background: planning, a transfer queue that runs one job per drive at a
//! time, questions to the user (name clashes, errors), results, and the undo journal.
//! The dialogs and the transfer panel are drawn in `ops_ui.rs`.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use myproject_core::path::display_path;
use myproject_ops::{
    exec::{
        self, Conflict, Control, ErrorChoice, Observer, Options, Policy, Progress, Report,
        Resolution, StepError,
    },
    journal::Journal,
    names::{UniqueStyle, invalid_name_reason, same_path, unique_path},
    plan::{self, Kind, Plan, display_name},
    platform::Platform,
    step::Step,
};

use crate::{
    app::{App, Msg},
    session::Session,
    winops::{self, WinPlatform},
};

const JOURNAL_FILE: &str = "journal.json";
pub(crate) const TOAST_TIME: Duration = Duration::from_secs(8);

pub(crate) enum JobEvent {
    Planned(Box<Plan>, Vec<String>),
    Progress(Progress),
    Conflict(Box<Conflict>, Sender<(Resolution, bool)>),
    Error(Box<StepError>, Sender<ErrorChoice>),
    Finished(Box<Report>),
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
    Undo {
        entry: u64,
        label: String,
    },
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
    volumes: Vec<String>,
    pub progress: Progress,
    pub started: Option<Instant>,
    /// Smoothed bytes per second.
    pub speed: f64,
    sample: Option<(Instant, u64)>,
    pub conflict: Option<(Conflict, Sender<(Resolution, bool)>)>,
    pub error: Option<(StepError, Sender<ErrorChoice>)>,
    /// "Do this for all remaining conflicts" checkbox state.
    pub apply_all: bool,
    /// A paste after Cut: the clipboard is cleared once the move succeeds.
    from_cut: bool,
}

impl Job {
    fn new(id: u64, what: What, phase: Phase) -> Self {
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
            from_cut: false,
        }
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
            What::Undo { label, .. } => format!("Undoing \"{label}\""),
        }
    }

    /// The journal label once finished, e.g. "Copied 3 items to Documents".
    fn done_label(&self) -> String {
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
            What::Undo { label, .. } => format!("Undid \"{label}\""),
        }
    }

    pub fn has_question(&self) -> bool {
        self.conflict.is_some() || self.error.is_some()
    }

    /// Seconds left at the current speed.
    pub fn eta(&self) -> Option<f64> {
        let left = self
            .progress
            .bytes_total
            .saturating_sub(self.progress.bytes_done);
        (self.speed > 1.0 && left > 0).then(|| left as f64 / self.speed)
    }

    fn update_speed(&mut self) {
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
pub(crate) fn items(paths: &[PathBuf]) -> String {
    match paths {
        [one] => format!("\"{}\"", display_name(one)),
        many => format!("{} items", many.len()),
    }
}

fn folder_name(p: &Path) -> String {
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
}

/// Inline rename in progress.
pub(crate) struct Rename {
    pub path: PathBuf,
    pub text: String,
    /// Focus and select the name (without extension) the next time the field is shown.
    pub focus: bool,
    pub is_dir: bool,
}

/// Waiting for "Delete permanently?" confirmation.
pub(crate) struct ConfirmDelete {
    pub paths: Vec<PathBuf>,
    /// True when the drive has no Recycle Bin (as opposed to Shift+Delete).
    pub no_bin: bool,
}

#[derive(Default)]
pub(crate) struct Ops {
    pub jobs: Vec<Job>,
    next_job: u64,
    pub journal: Journal,
    pub toast: Option<Toast>,
    pub confirm: Option<ConfirmDelete>,
    /// Close was requested while jobs were running.
    pub confirm_quit: bool,
    pub quitting: bool,
}

impl Ops {
    pub fn load() -> Self {
        let journal = Session::read_config(JOURNAL_FILE)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self {
            journal,
            ..Self::default()
        }
    }

    fn save_journal(&self) -> Result<(), String> {
        let json = serde_json::to_string(&self.journal).map_err(|e| e.to_string())?;
        Session::write_config(JOURNAL_FILE, &json).map_err(|e| e.to_string())
    }

    pub fn active(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter().filter(|j| j.phase != Phase::Review)
    }

    pub fn busy(&self) -> bool {
        self.jobs
            .iter()
            .any(|j| matches!(j.phase, Phase::Running | Phase::Planning))
    }

    /// A dialog is waiting for the user (keyboard shortcuts pause meanwhile).
    pub fn modal_open(&self) -> bool {
        self.confirm.is_some()
            || self.confirm_quit
            || self
                .jobs
                .iter()
                .any(|j| j.phase == Phase::Review || j.has_question())
    }
}

/// Forwards progress to the UI thread and blocks on the user's answers.
struct ChannelObserver {
    id: u64,
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl ChannelObserver {
    fn send(&self, ev: JobEvent) {
        let _ = self.tx.send(Msg::Job(self.id, ev));
        self.ctx.request_repaint();
    }
}

impl Observer for ChannelObserver {
    fn progress(&mut self, progress: &Progress) {
        self.send(JobEvent::Progress(progress.clone()));
    }

    fn conflict(&mut self, conflict: &Conflict) -> (Resolution, bool) {
        let (reply, answer) = mpsc::channel();
        self.send(JobEvent::Conflict(Box::new(conflict.clone()), reply));
        answer.recv().unwrap_or((Resolution::Skip, true))
    }

    fn error(&mut self, error: &StepError) -> ErrorChoice {
        let (reply, answer) = mpsc::channel();
        self.send(JobEvent::Error(Box::new(error.clone()), reply));
        answer.recv().unwrap_or(ErrorChoice::Cancel)
    }
}

/// For quick operations run on the UI thread: never asks, skips problems and reports them.
struct QuietObserver;

impl Observer for QuietObserver {
    fn progress(&mut self, _: &Progress) {}
    fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
        (Resolution::Skip, true)
    }
    fn error(&mut self, _: &StepError) -> ErrorChoice {
        ErrorChoice::Skip
    }
}

impl App {
    // ---- starting jobs ------------------------------------------------------------

    /// Paths of the selected items on side `s`.
    pub(crate) fn selected_paths(&self, s: usize) -> Vec<PathBuf> {
        self.pane(s)
            .selected_entries()
            .map(|e| e.path.clone())
            .collect()
    }

    fn add_job(&mut self, what: What, phase: Phase) -> usize {
        self.ops.next_job += 1;
        self.ops.jobs.push(Job::new(self.ops.next_job, what, phase));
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
    ) {
        if sources.is_empty() {
            self.notify("Select something first.");
            return;
        }
        let what = What::Transfer {
            kind: kind.unwrap_or(Kind::Copy),
            sources: sources.clone(),
            dest: dest.clone(),
        };
        let i = self.add_job(what, Phase::Planning);
        let job = &mut self.ops.jobs[i];
        job.from_cut = from_cut;
        let (id, control) = (job.id, job.control.clone());
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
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
            let _ = tx.send(Msg::Job(id, JobEvent::Planned(Box::new(plan), volumes)));
            ctx.request_repaint();
        });
    }

    /// Runs prepared steps in the background right away (recycle, delete, undo).
    fn start_steps(&mut self, what: What, steps: Vec<Step>, policy: Policy) {
        let i = self.add_job(what, Phase::Running);
        self.ops.jobs[i].options.policy = policy;
        self.spawn_execute(i, steps);
    }

    fn spawn_execute(&mut self, i: usize, steps: Vec<Step>) {
        let job = &mut self.ops.jobs[i];
        job.phase = Phase::Running;
        job.started = Some(Instant::now());
        let (id, control, options) = (job.id, job.control.clone(), job.options);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let mut observer = ChannelObserver {
                id,
                tx: tx.clone(),
                ctx: ctx.clone(),
            };
            let report = exec::execute(steps, &WinPlatform, options, &control, &mut observer);
            let _ = tx.send(Msg::Job(id, JobEvent::Finished(Box::new(report))));
            ctx.request_repaint();
        });
    }

    /// Called from the preview dialog.
    pub(crate) fn approve_job(&mut self, id: u64) {
        if let Some(job) = self.ops.jobs.iter_mut().find(|j| j.id == id) {
            job.phase = Phase::Queued;
        }
        self.pump_queue();
    }

    pub(crate) fn drop_job(&mut self, id: u64) {
        self.ops.jobs.retain(|j| j.id != id);
    }

    /// Starts queued transfers whose drives are free. Jobs on different drives run in parallel.
    pub(crate) fn pump_queue(&mut self) {
        for i in 0..self.ops.jobs.len() {
            if self.ops.jobs[i].phase != Phase::Queued {
                continue;
            }
            let vols = &self.ops.jobs[i].volumes;
            let busy =
                self.ops.jobs.iter().any(|j| {
                    j.phase == Phase::Running && j.volumes.iter().any(|v| vols.contains(v))
                });
            if !busy {
                let steps = self.ops.jobs[i]
                    .plan
                    .as_mut()
                    .map(|p| std::mem::take(&mut p.steps))
                    .unwrap_or_default();
                self.spawn_execute(i, steps);
            }
        }
    }

    /// Lets a queued job start now, in parallel with whatever is using its drive.
    pub(crate) fn force_start(&mut self, id: u64) {
        if let Some(i) = self.ops.jobs.iter().position(|j| j.id == id)
            && self.ops.jobs[i].phase == Phase::Queued
        {
            self.ops.jobs[i].volumes.clear();
            self.pump_queue();
        }
    }

    // ---- worker events ------------------------------------------------------------

    pub(crate) fn job_event(&mut self, id: u64, ev: JobEvent) {
        let Some(i) = self.ops.jobs.iter().position(|j| j.id == id) else {
            // The job was dismissed; unblock its worker.
            match ev {
                JobEvent::Conflict(_, reply) => {
                    let _ = reply.send((Resolution::Skip, true));
                }
                JobEvent::Error(_, reply) => {
                    let _ = reply.send(ErrorChoice::Cancel);
                }
                _ => {}
            }
            return;
        };
        let job = &mut self.ops.jobs[i];
        match ev {
            JobEvent::Planned(plan, volumes) => {
                if let What::Transfer { kind, .. } = &mut job.what {
                    *kind = plan.kind;
                }
                job.volumes = volumes;
                if job.control.is_cancelled() {
                    self.ops.jobs.remove(i);
                    if self.ops.quitting && !self.ops.busy() {
                        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    return;
                }
                job.progress.bytes_total = plan.bytes;
                let review = plan.needs_review();
                job.plan = Some(*plan);
                if review {
                    job.phase = Phase::Review;
                } else {
                    job.phase = Phase::Queued;
                    self.pump_queue();
                }
            }
            JobEvent::Progress(p) => {
                job.progress = p;
                job.update_speed();
            }
            JobEvent::Conflict(c, reply) => {
                if job.control.is_cancelled() {
                    let _ = reply.send((Resolution::Skip, true));
                } else {
                    job.apply_all = false;
                    job.conflict = Some((*c, reply));
                }
            }
            JobEvent::Error(e, reply) => {
                if job.control.is_cancelled() {
                    let _ = reply.send(ErrorChoice::Cancel);
                } else {
                    job.error = Some((*e, reply));
                }
            }
            JobEvent::Finished(report) => {
                let job = self.ops.jobs.remove(i);
                self.finish_job(job, *report);
                self.pump_queue();
            }
        }
    }

    fn finish_job(&mut self, job: Job, report: Report) {
        let mut text = job.done_label();
        let mut undo = None;
        match &job.what {
            What::Undo { entry, .. } => {
                if report.errors.is_empty() && !report.cancelled {
                    self.ops.journal.mark_undone(*entry);
                }
            }
            _ => {
                let id = self.ops.journal.record(text.clone(), &report);
                if report.undoable {
                    undo = id;
                }
            }
        }
        if let Err(e) = self.ops.save_journal() {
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
        let details: Vec<String> = report.errors.iter().map(StepError::message).collect();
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
        self.show_results(&report.results);
        if self.ops.quitting && !self.ops.busy() {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Selects new items in every visible pane showing the folder they were created in.
    fn show_results(&mut self, results: &[PathBuf]) {
        let Some(parent) = results.first().and_then(|p| p.parent()) else {
            return;
        };
        let here: Vec<PathBuf> = results
            .iter()
            .filter(|p| p.parent() == Some(parent))
            .cloned()
            .collect();
        for s in 0..if self.split { 2 } else { 1 } {
            if self.current(s).is_some_and(|c| same_path(&c, parent)) {
                self.pane_mut(s).refresh_selecting(&here);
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
        if files.is_empty() {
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

    /// Runs a small operation immediately on this thread and records it for undo.
    fn run_now(&mut self, label: String, steps: Vec<Step>) -> Report {
        let report = exec::execute(
            steps,
            &WinPlatform,
            Options {
                policy: Policy::Skip,
                verify: false,
            },
            &Control::default(),
            &mut QuietObserver,
        );
        self.ops.journal.record(label, &report);
        if let Err(e) = self.ops.save_journal() {
            self.notify(format!("Couldn't save the undo history: {e}"));
        }
        report
    }

    pub(crate) fn new_folder(&mut self, s: usize) {
        let Some(dir) = self.current(s) else { return };
        let plain = dir.join("New folder");
        let path = if std::fs::symlink_metadata(&plain).is_err() {
            plain
        } else {
            unique_path(&dir, "New folder", true, UniqueStyle::Numbered)
        };
        let name = display_name(&path);
        let report = self.run_now(
            format!("Created folder \"{name}\""),
            vec![Step::MkDir(path.clone())],
        );
        if let Some(e) = report.errors.first() {
            self.notify(e.message());
            return;
        }
        self.pane_mut(s)
            .refresh_selecting(std::slice::from_ref(&path));
        self.sides[s].rename = Some(Rename {
            path,
            text: name,
            focus: true,
            is_dir: true,
        });
    }

    /// F2: edit the name of the item under the cursor (or the first selected one).
    pub(crate) fn begin_rename(&mut self, s: usize) {
        let pane = self.pane(s);
        let entry = pane
            .cursor_entry()
            .filter(|e| pane.selected_entries().any(|x| x.path == e.path))
            .or_else(|| pane.selected_entries().next());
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
        // Windows drops trailing spaces and dots, so do it visibly.
        let new = r.text.trim().trim_end_matches('.').to_owned();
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
        let Some(parent) = r.path.parent() else {
            return true;
        };
        let dst = parent.join(&new);
        if !same_path(&dst, &r.path) && std::fs::symlink_metadata(&dst).is_ok() {
            return keep(
                self,
                format!("There's already an item named \"{new}\" here."),
                r,
            );
        }
        let report = self.run_now(
            format!("Renamed \"{old}\" to \"{new}\""),
            vec![Step::Move {
                src: r.path.clone(),
                dst: dst.clone(),
                size: 0,
            }],
        );
        if let Some(e) = report.errors.first() {
            let msg = e.message();
            return keep(self, msg, r);
        }
        self.pane_mut(s).refresh_selecting(&[dst]);
        true
    }

    /// Ctrl+Z: reverses the most recent operation that hasn't been undone.
    pub(crate) fn undo_last(&mut self) {
        match self.ops.journal.entries.iter().rev().find(|e| !e.undone) {
            None => self.notify("Nothing to undo."),
            Some(e) if !e.undoable => self.notify(format!(
                "\"{}\" can't be undone because items were deleted permanently.",
                e.label
            )),
            Some(e) => {
                let id = e.id;
                self.undo_entry(id);
            }
        }
    }

    pub(crate) fn undo_entry(&mut self, id: u64) {
        if self.ops.journal.next_undo().map(|e| e.id) != Some(id) {
            self.notify("Undo the newer operations first.");
            return;
        }
        let running = self
            .ops
            .jobs
            .iter()
            .any(|j| matches!(&j.what, What::Undo { entry, .. } if *entry == id));
        if running {
            return;
        }
        let Some(entry) = self.ops.journal.get(id) else {
            return;
        };
        let (label, steps) = (entry.label.clone(), entry.undo.clone());
        self.ops.toast = None;
        self.start_steps(What::Undo { entry: id, label }, steps, Policy::KeepBoth);
    }

    /// Window close with jobs running: ask first; afterwards cancel and close when they stop.
    pub(crate) fn check_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.ops.busy() && !self.ops.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ops.confirm_quit = true;
        }
    }

    pub(crate) fn quit_cancelling_jobs(&mut self) {
        self.ops.confirm_quit = false;
        self.ops.quitting = true;
        for job in &mut self.ops.jobs {
            job.cancel();
        }
        self.ops
            .jobs
            .retain(|j| matches!(j.phase, Phase::Running | Phase::Planning));
        if !self.ops.busy() {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
