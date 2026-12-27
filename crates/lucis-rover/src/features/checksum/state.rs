//! Feature state and non-rendering logic.

use crate::services::{
    tasks::{self, CancelToken, Task},
    wake::Wake,
};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, TryRecvError},
};

use crate::checksum::{self, Algo};
use lucis_rover_ops::{names, osfs};

pub(super) type Done = (usize, Vec<Algo>, Result<Vec<String>, String>);

enum ScanEvent {
    /// A listed file's size, read by the worker instead of the UI thread.
    Sized(usize, u64),
    Hashed(Done),
    /// Shares the digest FIFO so completion cannot overtake the last result.
    Finished,
}

pub(super) struct Shared {
    pub(super) done: AtomicU64,
    pub(super) cancel: CancelToken,
    pub(super) current: AtomicUsize,
}

pub(super) struct Job {
    task: Task<()>,
    pub(super) shared: Arc<Shared>,
    pub(super) total: u64,
    rx: Receiver<ScanEvent>,
    finished: bool,
}

pub(super) struct Row {
    pub(super) path: PathBuf,
    pub(super) size: Option<u64>,
    pub(super) hex: [Option<String>; 6],
    /// Digest the row is checked against (from a checksum list).
    pub(super) expected: Option<(Algo, String)>,
    pub(super) error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Verdict {
    Ok,
    Failed,
    Missing,
    Pending,
}

impl Row {
    fn needs(&self, algo: Algo, on: &[bool; 6]) -> bool {
        self.error.is_none()
            && (on[algo.index()] || self.expected.as_ref().is_some_and(|e| e.0 == algo))
            && self.hex[algo.index()].is_none()
    }

    pub(super) fn new(path: PathBuf, expected: Option<(Algo, String)>) -> Row {
        let meta = osfs::metadata(&path);
        let error = match &meta {
            Ok(m) if m.is_file() => None,
            Ok(_) => Some("Not a file".to_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some("Missing".to_owned()),
            Err(e) => Some(e.to_string()),
        };
        Row {
            size: meta.ok().map(|m| m.len()),
            path,
            hex: Default::default(),
            expected,
            error,
        }
    }

    /// A row from a checksum list. Lists can hold thousands of entries on a slow share, so the
    /// worker checks each file instead of the UI thread.
    pub(super) fn listed(path: PathBuf, expected: (Algo, String)) -> Row {
        Row {
            size: None,
            path,
            hex: Default::default(),
            expected: Some(expected),
            error: None,
        }
    }

    pub(super) fn verdict(&self) -> Option<Verdict> {
        let (algo, want) = self.expected.as_ref()?;
        Some(if self.error.is_some() {
            Verdict::Missing
        } else {
            match &self.hex[algo.index()] {
                Some(h) if h == want => Verdict::Ok,
                Some(_) => Verdict::Failed,
                None => Verdict::Pending,
            }
        })
    }
}

pub(crate) struct Checksums {
    pub(super) rows: Vec<Row>,
    pub(super) on: [bool; 6],
    /// The checksum list being verified.
    pub(super) list: Option<PathBuf>,
    pub(super) pasted: String,
    pub(super) job: Option<Job>,
    pub(super) status: Option<String>,
}

impl Checksums {
    pub(crate) fn running(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn new(rows: Vec<Row>, on: [bool; 6], list: Option<PathBuf>, wake: &Wake) -> Self {
        let mut c = Checksums {
            rows,
            on,
            list,
            pasted: String::new(),
            job: None,
            status: None,
        };
        c.start(wake);
        c
    }

    pub(super) fn algos(&self) -> Vec<Algo> {
        Algo::ALL
            .into_iter()
            .filter(|a| self.on[a.index()])
            .collect()
    }

    /// Hashes whatever is still missing for the ticked algorithms (and listed digests).
    pub(super) fn start(&mut self, wake: &Wake) {
        self.cancel();
        let on = self.on;
        let work: Vec<(usize, PathBuf, Vec<Algo>, bool)> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let want: Vec<Algo> = Algo::ALL.into_iter().filter(|a| r.needs(*a, &on)).collect();
                (!want.is_empty()).then(|| (i, r.path.clone(), want, r.size.is_none()))
            })
            .collect();
        if work.is_empty() {
            return;
        }
        let total = work
            .iter()
            .map(|(i, ..)| self.rows[*i].size.unwrap_or(0))
            .sum();
        let shared = Arc::new(Shared {
            done: AtomicU64::new(0),
            cancel: CancelToken::default(),
            current: AtomicUsize::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let sh = shared.clone();
        let worker_wake = wake.clone();
        let task = tasks::spawn("checksums", wake, shared.cancel.clone(), move || {
            let send = |event| {
                let sent = tx.send(event).is_ok();
                if sent {
                    worker_wake.request();
                }
                sent
            };
            // Size every listed file first, so the progress total is known before hashing starts.
            let mut work = work;
            let mut unusable = Vec::new();
            for (i, path, algos, unchecked) in &work {
                if !*unchecked {
                    continue;
                }
                if sh.cancel.is_cancelled() {
                    break;
                }
                sh.current.store(i + 1, Ordering::Relaxed);
                let event = match osfs::metadata(path) {
                    Ok(m) if m.is_file() => ScanEvent::Sized(*i, m.len()),
                    checked => {
                        unusable.push(*i);
                        let error = match checked {
                            Ok(_) => "Not a file".to_owned(),
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                                "Missing".to_owned()
                            }
                            Err(e) => e.to_string(),
                        };
                        ScanEvent::Hashed((*i, algos.clone(), Err(error)))
                    }
                };
                if !send(event) {
                    return;
                }
            }
            work.retain(|(i, ..)| !unusable.contains(i));
            for (i, path, algos, _) in work {
                if sh.cancel.is_cancelled() {
                    break;
                }
                sh.current.store(i + 1, Ordering::Relaxed);
                let r = checksum::hash_file(&path, &algos, &sh.done, sh.cancel.flag());
                if sh.cancel.is_cancelled()
                    && r.as_ref()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::Interrupted)
                {
                    break;
                }
                let r = r.map_err(|e| e.to_string());
                if !send(ScanEvent::Hashed((i, algos, r))) {
                    return;
                }
            }
            send(ScanEvent::Finished);
        });
        match task {
            Ok(task) => {
                self.job = Some(Job {
                    task,
                    shared,
                    total,
                    rx,
                    finished: false,
                });
            }
            Err(error) => self.failed(error.to_string()),
        }
    }

    pub(super) fn cancel(&mut self) {
        if let Some(mut j) = self.job.take() {
            j.task.cancel();
            let result = j.task.try_take();
            let drained = self.drain(&mut j);
            if let Some(Err(error)) = result {
                self.failed(error.to_string());
            } else if let Err(error) = drained {
                self.failed(error);
            }
        }
    }

    fn drain(&mut self, j: &mut Job) -> Result<bool, String> {
        if j.finished {
            return Ok(true);
        }
        loop {
            match j.rx.try_recv() {
                Ok(ScanEvent::Sized(i, len)) => {
                    self.rows[i].size = Some(len);
                    j.total += len;
                }
                Ok(ScanEvent::Hashed((i, algos, result))) => {
                    let row = &mut self.rows[i];
                    match result {
                        Ok(hex) => {
                            for (a, h) in algos.into_iter().zip(hex) {
                                row.hex[a.index()] = Some(h);
                            }
                        }
                        Err(error) => row.error = Some(error),
                    }
                }
                Ok(ScanEvent::Finished) => {
                    j.finished = true;
                    return Ok(true);
                }
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => {
                    return Err("Checksum worker stopped before reporting completion.".into());
                }
            }
        }
    }

    pub(super) fn poll(&mut self) {
        if let Some(mut j) = self.job.take() {
            let result = j.task.try_take();
            let drained = self.drain(&mut j);
            match result {
                None => self.job = Some(j),
                Some(Err(error)) => self.failed(error.to_string()),
                Some(Ok(())) => match drained {
                    Ok(true) => {}
                    Ok(false) => {
                        self.failed("Checksum worker stopped before reporting completion.".into());
                    }
                    Err(error) => self.failed(error),
                },
            }
        }
    }

    fn failed(&mut self, error: String) {
        self.status = Some(error.clone());
        for row in &mut self.rows {
            if Algo::ALL.into_iter().any(|a| row.needs(a, &self.on)) {
                row.error = Some(error.clone());
            }
        }
    }

    /// The row and algorithm whose digest equals the pasted one.
    pub(super) fn pasted_match(&self) -> Option<Result<(usize, Algo), ()>> {
        let want = checksum::normalize(&self.pasted)?;
        Some(
            self.rows
                .iter()
                .enumerate()
                .find_map(|(i, r)| {
                    Algo::ALL
                        .into_iter()
                        .find(|a| r.hex[a.index()].as_deref() == Some(want.as_str()))
                        .map(|a| (i, a))
                })
                .ok_or(()),
        )
    }

    /// For exactly two files: whether they match, by the first algorithm both have.
    pub(super) fn pair_verdict(&self) -> Option<(bool, Algo)> {
        let [a, b] = self.rows.as_slice() else {
            return None;
        };
        if self.list.is_some() {
            return None;
        }
        Algo::ALL.into_iter().find_map(|x| {
            let i = x.index();
            Some((a.hex[i].as_ref()? == b.hex[i].as_ref()?, x))
        })
    }

    pub(super) fn save(&mut self, algo: Algo) {
        let items: Vec<(&Path, &str)> = self
            .rows
            .iter()
            .filter_map(|r| Some((r.path.as_path(), r.hex[algo.index()].as_deref()?)))
            .collect();
        if items.is_empty() {
            return;
        }
        let paths: Vec<&Path> = items.iter().map(|i| i.0).collect();
        let Some(base) = checksum::common_folder(&paths) else {
            return;
        };
        let stem = match paths.as_slice() {
            [one] => one
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            _ => "checksums".to_owned(),
        };
        let name = format!("{stem}.{}", algo.ext());
        let mut target = base.join(&name);
        if target.exists() {
            target = names::unique_path(&base, &name, false, names::UniqueStyle::Numbered);
        }
        let text = checksum::list_text(algo, &base, &items);
        self.status = Some(match osfs::write(&target, text) {
            Ok(()) => format!(
                "Saved {}",
                target.file_name().unwrap_or_default().to_string_lossy()
            ),
            Err(e) => format!("Couldn't save the list: {e}"),
        });
    }

    pub(super) fn all_text(&self) -> String {
        let mut out = String::new();
        for a in self.algos() {
            let items: Vec<(&Path, &str)> = self
                .rows
                .iter()
                .filter_map(|r| Some((r.path.as_path(), r.hex[a.index()].as_deref()?)))
                .collect();
            if items.is_empty() {
                continue;
            }
            if self.algos().len() > 1 {
                out.push_str(&format!("# {}\n", a.name()));
            }
            let paths: Vec<&Path> = items.iter().map(|i| i.0).collect();
            let base = checksum::common_folder(&paths).unwrap_or_default();
            out.push_str(&checksum::list_text(a, &base, &items));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn row() -> Row {
        Row {
            path: PathBuf::from(r"C:\fixture\file.txt"),
            size: Some(1),
            hex: Default::default(),
            expected: None,
            error: None,
        }
    }

    fn with_worker(
        rows: usize,
        work: impl FnOnce(CancelToken) + Send + 'static,
    ) -> (Checksums, mpsc::Sender<ScanEvent>) {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            done: AtomicU64::new(0),
            cancel: CancelToken::default(),
            current: AtomicUsize::new(0),
        });
        let cancel = shared.cancel.clone();
        let task = tasks::spawn(
            "checksum-test",
            &Wake::new(|_| {}),
            shared.cancel.clone(),
            move || work(cancel),
        )
        .unwrap();
        let mut on = [false; 6];
        on[Algo::Sha256.index()] = true;
        let checksums = Checksums {
            rows: (0..rows).map(|_| row()).collect(),
            on,
            list: None,
            pasted: String::new(),
            job: Some(Job {
                task,
                shared,
                total: rows as u64,
                rx,
                finished: false,
            }),
            status: None,
        };
        (checksums, tx)
    }

    fn running(rows: usize) -> (Checksums, mpsc::Sender<ScanEvent>, mpsc::Sender<()>) {
        let (keep, alive) = mpsc::channel();
        let (checksums, tx) = with_worker(rows, move |cancel| {
            while !cancel.is_cancelled() {
                match alive.recv_timeout(Duration::from_millis(1)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        });
        (checksums, tx, keep)
    }

    fn finish(checksums: &mut Checksums) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while checksums.job.is_some() {
            assert!(Instant::now() < deadline, "checksum task timed out");
            checksums.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn completion_consumes_the_final_digest_after_an_earlier_poll() {
        let (mut checksums, tx, keep) = running(2);
        let first = "a".repeat(64);
        let last = "b".repeat(64);
        tx.send(ScanEvent::Hashed((
            0,
            vec![Algo::Sha256],
            Ok(vec![first.clone()]),
        )))
        .unwrap();
        checksums.poll();
        assert!(checksums.job.is_some());
        assert_eq!(checksums.rows[0].hex[Algo::Sha256.index()], Some(first));

        tx.send(ScanEvent::Hashed((
            1,
            vec![Algo::Sha256],
            Ok(vec![last.clone()]),
        )))
        .unwrap();
        tx.send(ScanEvent::Finished).unwrap();
        drop(keep);
        finish(&mut checksums);
        assert!(checksums.job.is_none());
        assert_eq!(checksums.rows[1].hex[Algo::Sha256.index()], Some(last));
        assert!(checksums.status.is_none());
    }

    #[test]
    fn worker_disconnect_is_not_reported_as_successful_completion() {
        let (mut checksums, tx, keep) = running(1);
        drop(tx);
        drop(keep);
        finish(&mut checksums);
        assert!(checksums.job.is_none());
        assert!(
            checksums
                .status
                .as_deref()
                .is_some_and(|s| s.contains("before reporting completion"))
        );
        assert!(checksums.rows[0].hex.iter().all(Option::is_none));
    }

    #[test]
    fn cancellation_keeps_already_queued_digests() {
        let (mut checksums, tx, _keep) = running(2);
        let shared = checksums.job.as_ref().unwrap().shared.clone();
        let hex = "a".repeat(32);
        tx.send(ScanEvent::Hashed((
            0,
            vec![Algo::Md5],
            Ok(vec![hex.clone()]),
        )))
        .unwrap();
        checksums.cancel();
        assert!(checksums.job.is_none());
        assert!(shared.cancel.is_cancelled());
        assert_eq!(checksums.rows[0].hex[Algo::Md5.index()], Some(hex));
        assert!(checksums.rows[1].hex.iter().all(Option::is_none));
    }

    #[test]
    fn terminal_results_keep_the_task_owned_until_it_exits() {
        let (mut checksums, tx, keep) = running(1);
        let hex = "a".repeat(64);
        tx.send(ScanEvent::Hashed((
            0,
            vec![Algo::Sha256],
            Ok(vec![hex.clone()]),
        )))
        .unwrap();
        tx.send(ScanEvent::Finished).unwrap();
        checksums.poll();
        assert!(checksums.job.is_some());
        assert_eq!(checksums.rows[0].hex[Algo::Sha256.index()], Some(hex));
        drop(keep);
        finish(&mut checksums);
        assert!(checksums.status.is_none());
    }

    #[test]
    fn worker_panic_preserves_completed_digests_and_marks_pending_rows() {
        let (mut checksums, tx) = with_worker(2, |_| panic!("controlled checksum failure"));
        let hex = "a".repeat(64);
        tx.send(ScanEvent::Hashed((
            0,
            vec![Algo::Sha256],
            Ok(vec![hex.clone()]),
        )))
        .unwrap();
        drop(tx);
        finish(&mut checksums);
        assert_eq!(checksums.rows[0].hex[Algo::Sha256.index()], Some(hex));
        assert!(checksums.rows[0].error.is_none());
        assert!(
            checksums.rows[1]
                .error
                .as_deref()
                .is_some_and(|e| e.contains("controlled checksum failure"))
        );
        assert!(
            checksums
                .status
                .as_deref()
                .is_some_and(|e| e.contains("checksum-test"))
        );
    }

    #[test]
    fn listed_rows_are_checked_by_the_worker_not_when_the_list_opens() {
        let dir =
            std::env::temp_dir().join(format!("lucis-checksum-listed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.bin");
        std::fs::write(&file, b"abc").unwrap();
        let rows = vec![
            Row::listed(file, (Algo::Sha256, "x".into())),
            Row::listed(dir.join("gone.bin"), (Algo::Sha256, "x".into())),
        ];
        assert!(rows.iter().all(|r| r.size.is_none() && r.error.is_none()));
        let mut c = Checksums::new(rows, [false; 6], None, &Wake::new(|_| {}));
        for _ in 0..500 {
            c.poll();
            if c.job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(c.rows[0].size, Some(3));
        assert!(c.rows[0].hex[Algo::Sha256.index()].is_some());
        assert_eq!(c.rows[1].error.as_deref(), Some("Missing"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn list_verdict_does_not_confuse_pending_missing_or_mismatched_results() {
        let mut row = row();
        let expected = "a".repeat(64);
        row.expected = Some((Algo::Sha256, expected.clone()));
        assert!(row.verdict() == Some(Verdict::Pending));
        row.error = Some("Missing".into());
        assert!(row.verdict() == Some(Verdict::Missing));
        row.error = None;
        row.hex[Algo::Sha256.index()] = Some("b".repeat(64));
        assert!(row.verdict() == Some(Verdict::Failed));
        row.hex[Algo::Sha256.index()] = Some(expected);
        assert!(row.verdict() == Some(Verdict::Ok));
    }

    #[test]
    fn pair_comparison_requires_two_files_with_a_common_digest_and_no_list() {
        let mut checksums = Checksums {
            rows: vec![row(), row()],
            on: [false; 6],
            list: None,
            pasted: String::new(),
            job: None,
            status: None,
        };
        checksums.rows[0].hex[Algo::Md5.index()] = Some("a".repeat(32));
        checksums.rows[1].hex[Algo::Sha256.index()] = Some("b".repeat(64));
        assert!(checksums.pair_verdict().is_none());
        checksums.rows[0].hex[Algo::Sha256.index()] = Some("b".repeat(64));
        assert!(checksums.pair_verdict() == Some((true, Algo::Sha256)));
        checksums.rows[1].hex[Algo::Sha256.index()] = Some("c".repeat(64));
        assert!(checksums.pair_verdict() == Some((false, Algo::Sha256)));
        checksums.list = Some(PathBuf::from("SHA256SUMS"));
        assert!(checksums.pair_verdict().is_none());
        checksums.list = None;
        checksums.rows.pop();
        assert!(checksums.pair_verdict().is_none());
    }
}
