use super::{
    state::{JOURNAL_FILE, Job, Ops, Phase, QUEUE_FILE, SavedTransfer, StartError, What},
    worker::{Kind, MAX_UPDATES, Outcome, Worker},
};
use crate::services::{operation_changes::Changes, tasks::TaskError, wake::Wake};
use lucis_rover_ops::{
    exec::{
        self, Conflict, Control, ErrorChoice, Observer, Options, Progress, Report, Resolution,
        StepError,
    },
    journal::Journal,
    osfs,
    plan::Kind as TransferKind,
    platform::StdPlatform,
    step::Step,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WAIT: Duration = Duration::from_secs(10);

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lucis-owned-jobs-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, file: &str, value: &impl serde::Serialize) -> Result<(), String> {
        let json = serde_json::to_vec(value).map_err(|error| error.to_string())?;
        fs::write(self.0.join(file), json).map_err(|error| error.to_string())
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
            eprintln!(
                "Owned job fixture cleanup failed at {}: {error}",
                self.0.display()
            );
        }
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready() {
        assert!(Instant::now() < deadline, "owned job did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn outcome(job: &mut Job) -> Outcome {
    let mut result = None;
    until(|| {
        job.poll_worker();
        result = job.take_worker_outcome();
        result.is_some()
    });
    result.unwrap()
}

fn report(job: &mut Job) -> Report {
    match outcome(job) {
        Outcome::Finished(report) => *report,
        _ => panic!("expected an operation report"),
    }
}

fn transfer(source: &Path, destination: &Path) -> Job {
    Job::new(
        1,
        What::Transfer {
            kind: TransferKind::Copy,
            sources: vec![source.to_path_buf()],
            dest: destination.parent().unwrap().to_path_buf(),
        },
        Phase::Running,
    )
}

#[test]
fn legacy_history_is_visible_and_blocks_replay_without_blocking_unchanged_persistence_or_close() {
    use crate::services::stores::config::Configuration;

    for redo in [false, true] {
        let temp = Temp::new();
        let current = temp.0.join("current.txt");
        let previous = temp.0.join("previous.txt");
        let unstarted = temp.0.join("unstarted");
        fs::write(&current, b"foreign current occupant").unwrap();
        let steps = vec![
            Step::MkDir(unstarted.clone()),
            Step::Move {
                src: current.clone(),
                dst: previous.clone(),
                size: 24,
            },
        ];
        let bytes = serde_json::to_vec(&serde_json::json!({
            "entries": [{
                "id": 1,
                "time": 0,
                "label": "Legacy move",
                "undo": if redo { Vec::new() } else { steps.clone() },
                "undoable": true,
                "undone": redo,
                "redo": if redo { steps } else { Vec::new() }
            }],
            "next_id": 1
        }))
        .unwrap();
        fs::write(temp.0.join(JOURNAL_FILE), &bytes).unwrap();
        let (mut store, journal) = Configuration::load(
            Some(&temp.0),
            JOURNAL_FILE,
            8192,
            Journal::default(),
            Journal::validated,
        );
        assert!(store.error().is_none());
        let mut ops = Ops::from_saved(journal, Vec::new());
        assert!(ops.panel_visible() && ops.history_notice().is_some());
        assert!(ops.journal.prepare_undo(1).is_none() && ops.journal.prepare_redo().is_none());
        assert!(ops.mutation_block_reason().is_none() && ops.history_block_reason().is_none());
        ops.begin_quit(|journal| store.save_confirmed(journal), |_| Ok(()))
            .unwrap();
        assert!(ops.quit_ready(false));
        assert_eq!(fs::read(temp.0.join(JOURNAL_FILE)).unwrap(), bytes);
        assert_eq!(fs::read(&current).unwrap(), b"foreign current occupant");
        assert!(!previous.exists() && !unstarted.exists());
    }
}

struct Release(Arc<AtomicBool>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn held_wake() -> (Wake, mpsc::Receiver<()>, Release) {
    let released = Arc::new(AtomicBool::new(false));
    let release = Release(released.clone());
    let entered = AtomicBool::new(false);
    let (tx, rx) = mpsc::channel();
    let wake = Wake::new(move |delay| {
        if delay.is_zero() && !entered.swap(true, Ordering::AcqRel) {
            tx.send(()).unwrap();
            until(|| released.load(Ordering::Acquire));
        }
    });
    (wake, rx, release)
}

#[test]
fn program_completion_retries_only_its_original_live_question_outside_shutdown() {
    let mut ops = Ops::default();
    let mut job = Job::new(41, What::Trash(Vec::new()), Phase::Running);
    let path = PathBuf::from(r"C:\owned\original.txt");
    let (reply, answered) = mpsc::channel();
    job.error = Some((
        StepError {
            action: "move",
            kind: lucis_rover_core::error::FsErrorKind::InUse,
            path: path.clone(),
            reason: "owned lock".into(),
            holders: vec![],
            detail: String::new(),
        },
        reply,
    ));
    ops.jobs.push(job);
    let request = crate::services::lock_holders::Request { job: 41, path };
    assert!(!ops.retry_after_programs(&request, true).unwrap());
    ops.confirm_quit = true;
    assert!(!ops.retry_after_programs(&request, false).unwrap());
    ops.confirm_quit = false;
    let mut other = request.clone();
    other.job += 1;
    assert!(!ops.retry_after_programs(&other, false).unwrap());
    other = request.clone();
    other.path = PathBuf::from(r"C:\owned\replacement.txt");
    assert!(!ops.retry_after_programs(&other, false).unwrap());
    assert!(answered.try_recv().is_err());
    assert!(ops.jobs[0].error.is_some());
    assert!(ops.retry_after_programs(&request, false).unwrap());
    assert_eq!(answered.recv_timeout(WAIT).unwrap(), ErrorChoice::Retry);
    assert!(ops.jobs[0].error.is_none());
    assert!(!ops.retry_after_programs(&request, false).unwrap());

    let (reply, answered) = mpsc::channel();
    ops.jobs[0].error = Some((
        StepError {
            action: "move",
            kind: lucis_rover_core::error::FsErrorKind::InUse,
            path: request.path.clone(),
            reason: "owned lock".into(),
            holders: vec![],
            detail: String::new(),
        },
        reply,
    ));
    ops.jobs[0].control.cancel();
    assert!(!ops.retry_after_programs(&request, false).unwrap());
    assert!(answered.try_recv().is_err());
    ops.jobs[0].control = Arc::new(Control::default());
    drop(answered);
    assert!(ops.retry_after_programs(&request, false).is_err());
    assert!(ops.jobs[0].error.is_some());
}

#[test]
fn dismissal_and_repeated_close_keep_ownership_through_actual_worker_exit() {
    let temp = Temp::new();
    let (wake, published, release) = held_wake();
    let mut job = Job::new(1, What::Trash(Vec::new()), Phase::Running);
    job.start_worker(Kind::Execution, &wake, |_| {
        Outcome::Finished(Box::new(Report {
            done: 1,
            undoable: true,
            undo: vec![Step::MkDir("confirmed inverse".into())],
            ..Report::default()
        }))
    })
    .unwrap();
    published.recv_timeout(WAIT).unwrap();
    job.phase = Phase::Queued;
    let mut ops = Ops::default();
    ops.jobs.push(job);
    ops.dismiss_job(1);
    assert_eq!(ops.jobs.len(), 1);
    ops.jobs[0].poll_worker();
    assert!(ops.jobs[0].take_worker_outcome().is_none());
    assert!(matches!(
        ops.jobs[0].start_worker(Kind::NewFolder, &Wake::new(|_| {}), |_| {
            panic!("a second worker replaced its active owner")
        }),
        Err(StartError::Active)
    ));
    ops.begin_quit(
        |value| temp.write(JOURNAL_FILE, value),
        |value| temp.write(QUEUE_FILE, value),
    )
    .unwrap();
    assert!(ops.modal_open() && ops.busy());
    assert!(ops.gate_close(false, false) && !ops.quit_ready(false));
    ops.dismiss_job(1);
    assert_eq!(ops.jobs.len(), 1);
    drop(release);
    let report = report(&mut ops.jobs[0]);
    assert_eq!(report.done, 1);
    assert!(report.errors.is_empty());
    assert_eq!(report.undo, vec![Step::MkDir("confirmed inverse".into())]);
    ops.journal
        .record("completed before cancellation".into(), &report);
    ops.save_journal(|value| temp.write(JOURNAL_FILE, value))
        .unwrap();
    ops.jobs.clear();
    assert!(ops.quit_ready(false));
}

#[test]
fn history_ownership_serializes_mutations_through_result_application_not_just_worker_exit() {
    let mut ops = Ops::default();
    let original = ops
        .journal
        .record(
            "original operation".into(),
            &Report {
                done: 1,
                undoable: true,
                undo: vec![Step::MkDir("undo".into())],
                ..Report::default()
            },
        )
        .unwrap();
    let pending = ops.journal.prepare_undo(original).unwrap();
    ops.jobs
        .push(transfer(Path::new("source"), Path::new(r"output\source")));
    assert!(ops.history_block_reason().is_some());
    assert!(ops.mutation_block_reason().is_none());
    ops.jobs[0].phase = Phase::Queued;
    assert!(ops.history_block_reason().is_none());

    let (wake, published, release) = held_wake();
    let mut job = Job::new(
        2,
        What::Undo {
            entry: original,
            label: "original operation".into(),
        },
        Phase::Running,
    );
    job.history = Some(pending);
    job.start_worker(Kind::Execution, &wake, |_| {
        Outcome::Finished(Box::new(Report {
            done: 1,
            undoable: true,
            undo: vec![Step::MkDir("redo".into())],
            ..Report::default()
        }))
    })
    .unwrap();
    published.recv_timeout(WAIT).unwrap();
    job.cancel();
    job.phase = Phase::Queued;
    ops.jobs.push(job);
    assert!(ops.history_block_reason().is_some() && ops.mutation_block_reason().is_some());
    ops.jobs[1].poll_worker();
    assert!(ops.jobs[1].take_worker_outcome().is_none());
    assert!(ops.history_busy());
    drop(release);
    let report = report(&mut ops.jobs[1]);
    assert!(ops.history_block_reason().is_some() && ops.mutation_block_reason().is_some());
    ops.journal
        .finish(ops.jobs[1].history.take().unwrap(), &report);
    assert_eq!(ops.journal.next_redo().unwrap().id, original);
    assert!(
        ops.history_busy(),
        "the owner is still applying the outcome"
    );
    ops.jobs.pop();
    assert!(ops.history_block_reason().is_none() && ops.mutation_block_reason().is_none());
}

#[test]
fn bounded_progress_stays_fifo_and_cancel_preserves_the_terminal_report() {
    let control = Arc::new(Control::default());
    let attempted = Arc::new(AtomicUsize::new(0));
    let counter = attempted.clone();
    let mut worker = Worker::spawn(
        Kind::Execution,
        control.clone(),
        &Wake::new(|_| {}),
        move |observer| {
            for n in 0..MAX_UPDATES * 3 {
                counter.fetch_add(1, Ordering::Release);
                observer.progress(&Progress {
                    steps_done: n as u64,
                    ..Progress::default()
                });
            }
            Outcome::Finished(Box::new(Report {
                done: 1,
                undoable: true,
                undo: vec![Step::MkDir("retained receipt".into())],
                ..Report::default()
            }))
        },
    )
    .unwrap();
    until(|| attempted.load(Ordering::Acquire) > MAX_UPDATES);
    control.cancel();
    let mut seen = Vec::new();
    let mut finished = None;
    until(|| {
        for event in worker.poll() {
            if let super::state::JobEvent::Progress(progress) = event {
                seen.push(progress.steps_done);
            } else {
                panic!("unexpected question in a progress-only worker");
            }
        }
        finished = worker.take_finished();
        finished.is_some()
    });
    assert_eq!(seen, (0..seen.len() as u64).collect::<Vec<_>>());
    assert_eq!(seen.len(), MAX_UPDATES);
    let finished = finished.unwrap();
    assert!(finished.error.is_none());
    let Some(Outcome::Finished(report)) = finished.outcome else {
        panic!("missing terminal report")
    };
    assert!(report.cancelled && report.undoable);
    assert_eq!(report.done, 1);
    assert_eq!(report.undo, vec![Step::MkDir("retained receipt".into())]);
}

struct Quiet;

impl Observer for Quiet {
    fn progress(&mut self, _: &Progress) {}
    fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
        (Resolution::Skip, false)
    }
    fn error(&mut self, _: &StepError) -> ErrorChoice {
        ErrorChoice::Cancel
    }
}

#[cfg(windows)]
#[test]
fn late_task_wake_failure_keeps_actual_native_copy_bytes_guard_and_history() {
    use lucis_rover_platform::fs::FileReference;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    let temp = Temp::new();
    let folder = temp.0.join("output");
    fs::create_dir(&folder).unwrap();
    let name = OsString::from_wide(&[b'n'.into(), 0xd800, b'.'.into(), b' '.into()]);
    let source = temp.0.join(&name);
    let destination = folder.join(&name);
    let alias = folder.join(name.to_string_lossy().as_ref());
    osfs::write(&source, b"native producer bytes").unwrap();
    osfs::write(&alias, b"foreign display alias").unwrap();
    let steps = vec![Step::Copy {
        src: source.clone(),
        dst: destination.clone(),
        size: 21,
    }];
    let mut job = transfer(&source, &destination);
    job.changes = Changes::from_steps(&steps);
    let control = job.control.clone();
    let wake = Wake::new(|delay| {
        if delay.is_zero() {
            panic!("post-result wake failed");
        }
    });
    job.start_worker(Kind::Execution, &wake, move |_| {
        let report = exec::execute(
            steps,
            &StdPlatform,
            Options {
                verify: true,
                ..Options::default()
            },
            &control,
            &mut Quiet,
        );
        Outcome::Finished(Box::new(report))
    })
    .unwrap();
    let report = report(&mut job);
    assert_eq!(report.done, 1);
    assert!(report.cancelled && report.undoable && !report.irreversible);
    assert_eq!(report.errors.len(), 1);
    assert!(report.errors[0].reason.contains("post-result wake failed"));
    let [Step::TrashOwned(files)] = report.undo.as_slice() else {
        panic!("copy guard was lost")
    };
    assert_eq!(files[0].path, destination);
    assert_eq!(
        files[0].identity,
        FileReference::open(&destination).unwrap().identity()
    );
    assert_eq!(osfs::read(&source).unwrap(), b"native producer bytes");
    assert_eq!(osfs::read(&destination).unwrap(), b"native producer bytes");
    assert_eq!(osfs::read(&alias).unwrap(), b"foreign display alias");
    let mut journal = Journal::default();
    let id = journal
        .record("confirmed copy, failed wake".into(), &report)
        .unwrap();
    temp.write(JOURNAL_FILE, &journal).unwrap();
    let restored: Journal =
        serde_json::from_slice(&fs::read(temp.0.join(JOURNAL_FILE)).unwrap()).unwrap();
    assert_eq!(restored.next_undo().unwrap().id, id);
    assert_eq!(restored.next_undo().unwrap().undo, report.undo);
}

#[test]
fn missing_archive_outcome_keeps_real_output_and_blocks_automatic_history_replay() {
    use std::io::Read;

    let temp = Temp::new();
    let source = temp.0.join("source.txt");
    let destination = temp.0.join("output.zip");
    fs::write(&source, b"archive source bytes").unwrap();
    let pack = crate::zipjob::Pack::default();
    let mut job = Job::new(
        1,
        What::Compress {
            sources: vec![source.clone()],
            dest: destination.clone(),
            pack: pack.clone(),
        },
        Phase::Running,
    );
    job.changes.include(&destination);
    let control = job.control.clone();
    let input = source.clone();
    let output = destination.clone();
    job.start_worker(Kind::Archive, &Wake::new(|_| {}), move |_| {
        let report = crate::zipjob::compress(&[input], &output, &pack, &control, &mut |_| {});
        assert!(report.errors.is_empty());
        drop(report);
        panic!("failure before publishing the archive outcome");
    })
    .unwrap();
    let report = report(&mut job);
    assert!(report.cancelled && report.irreversible && !report.undoable);
    assert!(report.undo.is_empty());
    assert!(report.uncertain_paths.contains(&destination));
    assert!(report.errors[0].reason.contains("before publishing"));
    let mut archive = zip::ZipArchive::new(osfs::open(&destination).unwrap()).unwrap();
    let mut bytes = Vec::new();
    archive
        .by_name("source.txt")
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"archive source bytes");
    assert_eq!(fs::read(source).unwrap(), b"archive source bytes");
    drop(archive);
    let mut journal = Journal::default();
    journal.record(
        "older".into(),
        &Report {
            done: 1,
            undoable: true,
            undo: vec![Step::MkDir("old".into())],
            ..Report::default()
        },
    );
    let id = journal
        .record("unconfirmed archive".into(), &report)
        .unwrap();
    assert!(!journal.get(id).unwrap().undoable);
    assert!(journal.next_undo().is_none());
}

#[test]
fn preparation_panics_are_explicit_without_claiming_unconfirmed_mutation() {
    let temp = Temp::new();
    for kind in [Kind::Planning, Kind::NewFolder] {
        let mut job = Job::new(
            1,
            What::NewFolder {
                directory: temp.0.clone(),
                path: None,
                side: 0,
            },
            Phase::Planning,
        );
        job.start_worker(kind, &Wake::new(|_| {}), |_| panic!("preparation failed"))
            .unwrap();
        let report = report(&mut job);
        assert!(!report.irreversible && report.uncertain_paths.is_empty());
        assert_eq!(report.done, 0);
        assert!(report.errors[0].reason.contains("preparation failed"));
    }
}

fn question_case(disconnect: bool, missing_source: bool) {
    let temp = Temp::new();
    let source = temp.0.join("source");
    let folder = temp.0.join("output");
    fs::create_dir(&folder).unwrap();
    let destination = folder.join("source");
    if !missing_source {
        fs::write(&source, b"new source").unwrap();
    }
    fs::write(&destination, b"old destination").unwrap();
    let steps = vec![Step::Copy {
        src: source.clone(),
        dst: destination.clone(),
        size: 10,
    }];
    let mut job = transfer(&source, &destination);
    job.changes = Changes::from_steps(&steps);
    let requested = steps.clone();
    let control = job.control.clone();
    job.start_worker(Kind::Execution, &Wake::new(|_| {}), move |observer| {
        Outcome::Finished(Box::new(exec::execute(
            steps,
            &StdPlatform,
            Options::default(),
            &control,
            observer,
        )))
    })
    .unwrap();
    until(|| {
        job.poll_worker();
        job.has_question()
    });
    if disconnect {
        job.conflict = None;
        job.error = None;
    } else {
        // Keep the UI reply sender alive: cancellation must not depend on receiving its answer.
        job.control.cancel();
    }
    let report = report(&mut job);
    assert!(report.cancelled && !report.irreversible);
    assert_eq!(report.done, 0);
    assert_eq!(report.remaining, requested);
    assert!(report.undo.is_empty());
    assert_eq!(fs::read(&destination).unwrap(), b"old destination");
    if !missing_source {
        assert_eq!(fs::read(source).unwrap(), b"new source");
    }
    assert_eq!(
        report
            .errors
            .iter()
            .any(|e| e.reason.contains("question closed")),
        disconnect
    );
}

#[test]
fn cancelling_questions_does_not_wait_for_unanswered_ui_channels() {
    for missing_source in [false, true] {
        question_case(false, missing_source);
    }
}

#[test]
fn disconnected_questions_stop_explicitly_without_mutating_the_target() {
    for missing_source in [false, true] {
        question_case(true, missing_source);
    }
}

#[test]
fn spawn_failure_preserves_unattempted_undo_and_redo_without_unknown_effects() {
    for redo in [false, true] {
        let mut journal = Journal::default();
        let steps = vec![Step::MkDir("not attempted".into())];
        let id = journal
            .record(
                "original".into(),
                &Report {
                    done: 1,
                    undoable: true,
                    undo: steps.clone(),
                    ..Report::default()
                },
            )
            .unwrap();
        let what = if redo {
            journal.mark_undone(id, steps.clone());
            What::Redo {
                entry: id,
                label: "original".into(),
            }
        } else {
            What::Undo {
                entry: id,
                label: "original".into(),
            }
        };
        let mut job = Job::new(1, what, Phase::Running);
        job.history = Some(if redo {
            journal.prepare_redo().unwrap()
        } else {
            journal.prepare_undo(id).unwrap()
        });
        for n in 0..201 {
            journal.record(
                format!("newer operation {n}"),
                &Report {
                    done: 1,
                    undoable: true,
                    undo: vec![Step::MkDir(format!("newer-{n}").into())],
                    ..Report::default()
                },
            );
        }
        assert!(journal.get(id).is_none());
        let report = job.failed_to_start(
            TaskError::Spawn {
                name: "file-operation".into(),
                error: io::Error::other("injected thread creation failure"),
            },
            &journal,
        );
        assert!(!report.irreversible && report.uncertain_paths.is_empty());
        assert_eq!(report.remaining, steps);
        assert!(report.errors[0].reason.contains("thread creation failure"));
        let completion = journal.finish(job.history.take().unwrap(), &report);
        assert!(completion.recovered && completion.undo.is_none());
        if redo {
            assert_eq!(journal.next_redo().unwrap().id, id);
        } else {
            assert_eq!(journal.next_undo().unwrap().id, id);
        }
    }
}

#[test]
fn persistence_failures_gate_close_and_retry_keeps_frozen_transfer_intents() {
    let temp = Temp::new();
    let source = temp.0.join("source");
    let destination = temp.0.join("output").join("source");
    let mut ops = Ops::default();
    ops.jobs.push(transfer(&source, &destination));
    let expected = ops.unfinished();
    assert!(
        ops.begin_quit(
            |value| temp.write(JOURNAL_FILE, value),
            |value| fs::write(&temp.0, serde_json::to_vec(value).unwrap())
                .map_err(|error| error.to_string()),
        )
        .is_err()
    );
    assert!(!ops.quitting && !ops.jobs[0].control.is_cancelled());
    assert!(ops.queue_error.is_some());
    assert!(ops.gate_close(false, false));
    ops.begin_quit(
        |value| temp.write(JOURNAL_FILE, value),
        |value| temp.write(QUEUE_FILE, value),
    )
    .unwrap();
    assert!(ops.quitting && ops.jobs[0].control.is_cancelled());
    let frozen = fs::read(temp.0.join(QUEUE_FILE)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Vec<SavedTransfer>>(&frozen).unwrap(),
        expected
    );
    ops.jobs.clear();
    ops.journal.record(
        "completed changes".into(),
        &Report {
            done: 1,
            undoable: true,
            undo: vec![Step::MkDir(source)],
            ..Report::default()
        },
    );
    assert!(
        ops.save_journal(
            |value| fs::write(&temp.0, serde_json::to_vec(value).unwrap())
                .map_err(|error| error.to_string())
        )
        .is_err()
    );
    assert!(ops.journal_error.is_some());
    assert!(ops.gate_close(false, false) && !ops.quit_ready(false));
    ops.begin_quit(
        |value| temp.write(JOURNAL_FILE, value),
        |value| temp.write(QUEUE_FILE, value),
    )
    .unwrap();
    assert_eq!(fs::read(temp.0.join(QUEUE_FILE)).unwrap(), frozen);
    assert!(ops.quit_ready(false));
    let restored: Journal =
        serde_json::from_slice(&fs::read(temp.0.join(JOURNAL_FILE)).unwrap()).unwrap();
    assert!(restored.next_undo().is_some());
    ops.cancel_closing();
    assert!(!ops.quitting && !ops.confirm_quit);
    assert_eq!(ops.saved, expected);
    ops.save_queue(|value| temp.write(QUEUE_FILE, value))
        .unwrap();
    assert_eq!(fs::read(temp.0.join(QUEUE_FILE)).unwrap(), frozen);
}

#[test]
fn queued_transfers_require_a_confirmed_interrupted_intent_before_start_and_keep_frozen_state() {
    let temp = Temp::new();
    let source = temp.0.join("source");
    let destination = temp.0.join("output").join("source");
    let mut ops = Ops::default();
    let mut job = transfer(&source, &destination);
    job.phase = Phase::Queued;
    ops.jobs.push(job);
    let unstarted = ops.unfinished();
    assert!(!unstarted[0].interrupted);
    assert!(
        ops.arm_queued(0, |snapshot| {
            assert!(snapshot[0].interrupted);
            Err("Owned publication failure".into())
        })
        .is_err()
    );
    assert_eq!(ops.jobs[0].phase, Phase::Queued);
    assert_eq!(ops.unfinished(), unstarted);
    assert!(!ops.jobs[0].control.is_cancelled() && ops.jobs[0].worker.is_none());
    assert!(ops.mutation_block_reason().is_some());

    ops.arm_queued(0, |value| temp.write(QUEUE_FILE, value))
        .unwrap();
    assert_eq!(ops.jobs[0].phase, Phase::Running);
    let confirmed: Vec<SavedTransfer> =
        serde_json::from_slice(&fs::read(temp.0.join(QUEUE_FILE)).unwrap()).unwrap();
    assert!(confirmed[0].interrupted);
    assert_eq!(ops.unfinished(), confirmed);
    assert!(ops.mutation_block_reason().is_none());
    ops.begin_quit(
        |value| temp.write(JOURNAL_FILE, value),
        |value| temp.write(QUEUE_FILE, value),
    )
    .unwrap();
    ops.jobs.clear();
    assert_eq!(ops.queue_snapshot(), confirmed);
    assert!(
        ops.arm_queued(0, |_| panic!("Closing wrote a new transfer"))
            .is_err()
    );
    ops.save_queue(|_| panic!("Closing replaced the frozen transfer list"))
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Vec<SavedTransfer>>(&fs::read(temp.0.join(QUEUE_FILE)).unwrap())
            .unwrap(),
        confirmed
    );
    ops.cancel_closing();
    assert_eq!(ops.saved, confirmed);
}

#[test]
fn corrupt_operation_inputs_block_writes_and_close_until_explicit_preserving_recovery() {
    use crate::services::stores::config::Configuration;

    let temp = Temp::new();
    let journal_path = temp.0.join(JOURNAL_FILE);
    let queue_path = temp.0.join(QUEUE_FILE);
    let original = br#"{"version":2,"entries":[],"next_id":0,"new_receipts":["keep"]}"#;
    let bad_queue = br#"[{"kind":null,"sources":[],"dest":"C:\\owned","future_effect":true}]"#;
    fs::write(&journal_path, original).unwrap();
    fs::write(&queue_path, bad_queue).unwrap();
    let (mut journal_store, journal) =
        Configuration::load(Some(&temp.0), JOURNAL_FILE, 8192, Journal::default(), Ok);
    let (mut queue_store, saved) = Configuration::load(
        Some(&temp.0),
        QUEUE_FILE,
        8192,
        Vec::<SavedTransfer>::new(),
        Ok,
    );
    let mut ops = Ops::from_saved(journal, saved);
    ops.observe_persistence(journal_store.error(), queue_store.error());
    assert!(ops.persistence_pending() && ops.mutation_block_reason().is_some());
    ops.journal.record(
        "Retained current history".into(),
        &Report {
            done: 1,
            undoable: true,
            undo: vec![Step::MkDir(temp.0.join("owned inverse"))],
            ..Report::default()
        },
    );
    assert!(
        ops.begin_quit(
            |value| journal_store.save_confirmed(value),
            |_| panic!("Failed history confirmation advanced closing"),
        )
        .is_err()
    );
    assert!(!ops.quitting);
    assert_eq!(fs::read(&journal_path).unwrap(), original);
    assert_eq!(fs::read(&queue_path).unwrap(), bad_queue);

    let wake = Wake::new(|_| {});
    journal_store.prepare_recovery(&ops.journal, &wake);
    until(|| {
        journal_store.poll();
        !journal_store.busy()
    });
    journal_store.preserve_current(&ops.journal, &wake);
    until(|| {
        journal_store.poll();
        !journal_store.busy()
    });
    assert!(journal_store.error().is_none());
    assert!(
        journal_store
            .preserved()
            .iter()
            .any(|path| fs::read(path).unwrap() == original)
    );
    queue_store.prepare_recovery(&ops.queue_snapshot(), &wake);
    until(|| {
        queue_store.poll();
        !queue_store.busy()
    });
    queue_store.preserve_current(&ops.queue_snapshot(), &wake);
    until(|| {
        queue_store.poll();
        !queue_store.busy()
    });
    assert!(queue_store.error().is_none());
    assert!(
        queue_store
            .preserved()
            .iter()
            .any(|path| fs::read(path).unwrap() == bad_queue)
    );
    ops.observe_persistence(journal_store.error(), queue_store.error());
    assert!(!ops.persistence_pending() && ops.mutation_block_reason().is_none());
    let restored: Journal = serde_json::from_slice(&fs::read(journal_path).unwrap()).unwrap();
    assert_eq!(restored, ops.journal);
    ops.begin_quit(
        |value| journal_store.save_confirmed(value),
        |value| queue_store.save_confirmed(value),
    )
    .unwrap();
    assert!(ops.quitting && !ops.persistence_pending());
}
