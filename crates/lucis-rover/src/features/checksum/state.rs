//! Feature state and non-rendering logic.

use crate::services::wake::Wake;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, TryRecvError},
};

use crate::checksum::{self, Algo};
use lucis_rover_ops::{names, osfs};

pub(super) type Done = (usize, Vec<Algo>, Result<Vec<String>, String>);

enum ScanEvent {
    Hashed(Done),
    /// Shares the digest FIFO so completion cannot overtake the last result.
    Finished,
}

pub(super) struct Shared {
    pub(super) done: AtomicU64,
    pub(super) cancel: AtomicBool,
    pub(super) current: Mutex<Option<usize>>,
}

pub(super) struct Job {
    pub(super) shared: Arc<Shared>,
    pub(super) total: u64,
    rx: Receiver<ScanEvent>,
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
        let work: Vec<(usize, PathBuf, Vec<Algo>)> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.error.is_none())
            .filter_map(|(i, r)| {
                let want: Vec<Algo> = Algo::ALL
                    .into_iter()
                    .filter(|a| on[a.index()] || r.expected.as_ref().is_some_and(|e| e.0 == *a))
                    .filter(|a| r.hex[a.index()].is_none())
                    .collect();
                (!want.is_empty()).then(|| (i, r.path.clone(), want))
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
            cancel: AtomicBool::new(false),
            current: Mutex::new(None),
        });
        let (tx, rx) = mpsc::channel();
        let sh = shared.clone();
        let wake = wake.clone();
        std::thread::spawn(move || {
            let send = |event| {
                let sent = tx.send(event).is_ok();
                if sent {
                    wake.request();
                }
                sent
            };
            for (i, path, algos) in work {
                if sh.cancel.load(Ordering::Relaxed) {
                    break;
                }
                *sh.current.lock().unwrap() = Some(i);
                let r = checksum::hash_file(&path, &algos, &sh.done, &sh.cancel);
                if r.as_ref()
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
        self.job = Some(Job { shared, total, rx });
    }

    pub(super) fn cancel(&mut self) {
        if let Some(j) = self.job.take() {
            j.shared.cancel.store(true, Ordering::Relaxed);
            if let Err(error) = self.drain(&j) {
                self.status = Some(error);
            }
        }
    }

    fn drain(&mut self, j: &Job) -> Result<bool, String> {
        loop {
            match j.rx.try_recv() {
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
                Ok(ScanEvent::Finished) => return Ok(true),
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => {
                    return Err("Checksum worker stopped before reporting completion.".into());
                }
            }
        }
    }

    pub(super) fn poll(&mut self) {
        if let Some(j) = self.job.take() {
            match self.drain(&j) {
                Ok(false) => self.job = Some(j),
                Ok(true) => {}
                Err(error) => self.status = Some(error),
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

impl Drop for Checksums {
    fn drop(&mut self) {
        if let Some(j) = &self.job {
            j.shared.cancel.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> Row {
        Row {
            path: PathBuf::from(r"C:\fixture\file.txt"),
            size: Some(1),
            hex: Default::default(),
            expected: None,
            error: None,
        }
    }

    fn running(rows: usize) -> (Checksums, mpsc::Sender<ScanEvent>) {
        let (tx, rx) = mpsc::channel();
        let checksums = Checksums {
            rows: (0..rows).map(|_| row()).collect(),
            on: [false; 6],
            list: None,
            pasted: String::new(),
            job: Some(Job {
                shared: Arc::new(Shared {
                    done: AtomicU64::new(0),
                    cancel: AtomicBool::new(false),
                    current: Mutex::new(None),
                }),
                total: rows as u64,
                rx,
            }),
            status: None,
        };
        (checksums, tx)
    }

    #[test]
    fn completion_consumes_the_final_digest_after_an_earlier_poll() {
        let (mut checksums, tx) = running(2);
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
        checksums.poll();
        assert!(checksums.job.is_none());
        assert_eq!(checksums.rows[1].hex[Algo::Sha256.index()], Some(last));
        assert!(checksums.status.is_none());
    }

    #[test]
    fn worker_disconnect_is_not_reported_as_successful_completion() {
        let (mut checksums, tx) = running(1);
        drop(tx);
        checksums.poll();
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
        let (mut checksums, tx) = running(2);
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
        assert!(shared.cancel.load(Ordering::Relaxed));
        assert_eq!(checksums.rows[0].hex[Algo::Md5.index()], Some(hex));
        assert!(checksums.rows[1].hex.iter().all(Option::is_none));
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
