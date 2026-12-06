//! File operations in the background: planning, a transfer queue that runs one job per drive at a
//! time, questions to the user (name clashes, errors), results, and the undo journal.
//! The dialogs and the transfer panel are drawn in `view.rs`.

pub(crate) mod view;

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
use lucis_rover_core::path::display_path;
use lucis_rover_ops::{
    exec::{
        self, Conflict, Control, ErrorChoice, Observer, Options, Policy, Progress, Report,
        Resolution, StepError,
    },
    journal::Journal,
    names::{UniqueStyle, invalid_name_reason, same_path, special_name_warning, unique_path},
    plan::{self, Kind, Plan, display_name},
    platform::Platform,
    step::{LinkKind, Step},
};
use serde::{Deserialize, Serialize};

use crate::{
    app::{App, Msg},
    session::Session,
    winops::{self, WinPlatform},
};

const JOURNAL_FILE: &str = "journal.json";
const QUEUE_FILE: &str = "queue.json";
pub(crate) const TOAST_TIME: Duration = Duration::from_secs(8);

pub(crate) enum JobEvent {
    Planned(Box<Plan>, Vec<String>),
    NewFolderReady(PathBuf),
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
    /// Copy or move as asked (`None`: decided by the drives), kept for the saved queue.
    requested: Option<Kind>,
    /// "Start now": runs even while the queue is on hold or the drive is busy.
    forced: bool,
}

/// An unfinished transfer kept in `queue.json` so it survives closing the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedTransfer {
    pub kind: Option<Kind>,
    pub sources: Vec<PathBuf>,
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
            requested: None,
            forced: false,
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
/// "a symbolic link", "3 junctions".
fn links_phrase(kind: LinkKind, count: usize) -> String {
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
    /// Asking before a Recycle Bin move (the "Confirm before deleting" setting).
    pub recycle: bool,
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
    /// Closing the programs that lock the file in a job's error.
    pub closing: Option<Closing>,
    /// Transfers left unfinished last time, waiting for Resume or Discard.
    pub saved: Vec<SavedTransfer>,
    /// Queue on hold: queued transfers wait until it's released.
    pub held: bool,
    /// What `queue.json` holds now.
    queue_json: String,
}

/// The "Close programs" step of an error dialog.
pub(crate) struct Closing {
    pub job: u64,
    pub busy: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    pub error: Option<String>,
}

impl Ops {
    pub fn load() -> Self {
        let journal = Session::read_config(JOURNAL_FILE)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let queue_json = Session::read_config(QUEUE_FILE).unwrap_or_default();
        let saved = serde_json::from_str(&queue_json).unwrap_or_default();
        Self {
            journal,
            saved,
            queue_json,
            ..Self::default()
        }
    }

    /// The transfer panel has something to show.
    pub fn panel_visible(&self) -> bool {
        !self.saved.is_empty() || self.active().next().is_some()
    }

    pub fn queued(&self) -> usize {
        self.jobs
            .iter()
            .filter(|j| j.phase == Phase::Queued)
            .count()
    }

    /// Transfers that aren't finished: restored but not resumed, waiting, or running.
    fn unfinished(&self) -> Vec<SavedTransfer> {
        let mut list = self.saved.clone();
        for j in &self.jobs {
            let What::Transfer {
                kind,
                sources,
                dest,
            } = &j.what
            else {
                continue;
            };
            if j.control.is_cancelled() {
                continue;
            }
            list.push(SavedTransfer {
                kind: if j.phase == Phase::Planning {
                    j.requested
                } else {
                    Some(*kind)
                },
                sources: sources.clone(),
                dest: dest.clone(),
                policy: j.options.policy,
                verify: j.options.verify,
                interrupted: j.phase == Phase::Running,
            });
        }
        list
    }

    /// Writes `queue.json` when the unfinished transfers changed.
    fn save_queue(&mut self) {
        if self.quitting {
            return;
        }
        let Ok(json) = serde_json::to_string(&self.unfinished()) else {
            return;
        };
        if json != self.queue_json && Session::write_config(QUEUE_FILE, &json).is_ok() {
            self.queue_json = json;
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
    ) -> Option<u64> {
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
        self.ops.save_queue();
        Some(id)
    }

    /// Runs prepared steps in the background right away (recycle, delete, undo).
    pub(crate) fn start_steps(&mut self, what: What, steps: Vec<Step>, policy: Policy) {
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
        let i = self.add_job(what.clone(), Phase::Running);
        let job = &mut self.ops.jobs[i];
        job.started = Some(Instant::now());
        let (id, control) = (job.id, job.control.clone());
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let mut send = |p: &Progress| {
                let _ = tx.send(Msg::Job(id, JobEvent::Progress(p.clone())));
                ctx.request_repaint();
            };
            let report = match &what {
                What::Compress {
                    sources,
                    dest,
                    pack,
                } => crate::zipjob::compress(sources, dest, pack, &control, &mut send),
                What::Extract { archive, .. } => {
                    crate::zipjob::extract(archive, &control, &mut send)
                }
                _ => Report::default(),
            };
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
        self.ops.save_queue();
    }

    pub(crate) fn drop_job(&mut self, id: u64) {
        self.ops.jobs.retain(|j| j.id != id);
        self.ops.save_queue();
    }

    /// Restarts the transfers saved last time, in their order. Each is planned again; one that
    /// was interrupted skips the files it already copied.
    pub(crate) fn resume_saved(&mut self) {
        for t in std::mem::take(&mut self.ops.saved) {
            let Some(id) = self.start_transfer(t.kind, t.sources, t.dest, false) else {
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
        self.ops.save_queue();
    }

    /// Forgets one saved transfer, or all of them.
    pub(crate) fn discard_saved(&mut self, index: Option<usize>) {
        match index {
            Some(i) if i < self.ops.saved.len() => {
                self.ops.saved.remove(i);
            }
            _ => self.ops.saved.clear(),
        }
        self.ops.save_queue();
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
            self.ops.save_queue();
        }
    }

    pub(crate) fn set_queue_held(&mut self, held: bool) {
        self.ops.held = held;
        self.pump_queue();
    }

    /// Starts queued transfers whose drives are free. Jobs on different drives run in parallel.
    pub(crate) fn pump_queue(&mut self) {
        let mut started = false;
        for i in 0..self.ops.jobs.len() {
            if self.ops.jobs[i].phase != Phase::Queued
                || (self.ops.held && !self.ops.jobs[i].forced)
            {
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
                started = true;
            }
        }
        // Runs every frame: only write when a transfer started.
        if started {
            self.ops.save_queue();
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
                    self.ops.save_queue();
                } else {
                    job.phase = Phase::Queued;
                    self.pump_queue();
                    self.ops.save_queue();
                }
            }
            JobEvent::NewFolderReady(path) => {
                if job.control.is_cancelled() {
                    self.ops.jobs.remove(i);
                    if self.ops.quitting && !self.ops.busy() {
                        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    return;
                }
                if let What::NewFolder { path: prepared, .. } = &mut job.what {
                    *prepared = Some(path.clone());
                }
                self.spawn_execute(i, vec![Step::MkDir(path)]);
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
                self.ops.save_queue();
            }
        }
    }

    fn finish_job(&mut self, mut job: Job, report: Report) {
        self.folder_sizes_changed(&report.undo);
        // Tags follow moved and renamed items (and come back when a move is undone).
        if !self.tags.is_empty() {
            for step in report.undo.iter().rev() {
                if let Step::Move { src, dst, .. } = step {
                    self.tags.moved(dst, src);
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
        let mut undo = None;
        match &job.what {
            What::Undo { entry, .. } => {
                if report.errors.is_empty() && !report.cancelled {
                    let redo = if report.undoable {
                        report.undo.clone()
                    } else {
                        Vec::new()
                    };
                    self.ops.journal.mark_undone(*entry, redo);
                }
            }
            What::Redo { entry, .. } => {
                if report.errors.is_empty() && !report.cancelled {
                    self.ops
                        .journal
                        .mark_redone(*entry, report.undo.clone(), report.undoable);
                    if report.undoable {
                        undo = Some(*entry);
                    }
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
        let Some(dir) = self.current(s) else { return };
        let i = self.add_job(
            What::NewFolder {
                directory: dir.clone(),
                path: None,
                side: s,
            },
            Phase::Planning,
        );
        let (id, control) = (self.ops.jobs[i].id, self.ops.jobs[i].control.clone());
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            if control.is_cancelled() {
                let _ = tx.send(Msg::Job(
                    id,
                    JobEvent::NewFolderReady(dir.join("New folder")),
                ));
                ctx.request_repaint();
                return;
            }
            let plain = dir.join("New folder");
            let path = if std::fs::symlink_metadata(&plain).is_err() {
                plain
            } else {
                unique_path(&dir, "New folder", true, UniqueStyle::Numbered)
            };
            if tx
                .send(Msg::Job(id, JobEvent::NewFolderReady(path)))
                .is_ok()
            {
                ctx.request_repaint();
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

    /// Ctrl+Y: puts back the operation most recently undone.
    pub(crate) fn redo_last(&mut self) {
        let Some(e) = self.ops.journal.next_redo() else {
            self.notify("Nothing to redo.");
            return;
        };
        let (id, label, steps) = (e.id, e.label.clone(), e.redo.clone());
        let busy = self.ops.jobs.iter().any(|j| {
            matches!(&j.what, What::Undo { entry, .. } | What::Redo { entry, .. } if *entry == id)
        });
        if busy {
            return;
        }
        self.ops.toast = None;
        self.start_steps(What::Redo { entry: id, label }, steps, Policy::KeepBoth);
    }

    /// Window close with jobs running: ask first; afterwards cancel and close when they stop.
    pub(crate) fn check_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.ops.busy() && !self.ops.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ops.confirm_quit = true;
        }
    }

    /// Closes the app, stopping transfers. Unfinished ones stay in `queue.json` for next time.
    pub(crate) fn quit_cancelling_jobs(&mut self) {
        self.ops.save_queue();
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

fn should_open_inline_rename(current: Option<&Path>, parent: &Path, rename_open: bool) -> bool {
    !rename_open && current.is_some_and(|current| same_path(current, parent))
}

#[cfg(test)]
mod tests {
    use super::should_open_inline_rename;
    use std::path::Path;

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
}
