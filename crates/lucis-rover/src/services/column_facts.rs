//! File details the folder listing doesn't carry (dates created and accessed, owner, picture
//! dimensions, media length), read in the background for the visible Details rows.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::services::{
    tasks::{self, CancelToken, Task},
    wake::Wake,
};

/// Paths read per background batch.
const BATCH: usize = 48;
/// Remembered entries; the cache starts over past this.
const LIMIT: usize = 20_000;

/// Which slow details the shown columns need.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Wanted {
    pub times: bool,
    pub owner: bool,
    pub media: bool,
}

impl Wanted {
    pub(crate) fn any(self) -> bool {
        self.times || self.owner || self.media
    }

    fn covers(self, other: Wanted) -> bool {
        (self.times || !other.times) && (self.owner || !other.owner) && (self.media || !other.media)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Facts {
    pub created: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    pub owner: Option<String>,
    pub dimensions: Option<String>,
    pub length: Option<String>,
}

/// A batch's results: path, the modified time it was read for, and what was read.
type Read = Vec<(PathBuf, Option<SystemTime>, Facts)>;

struct Known {
    /// The listing's modified time when read; a change re-reads the file.
    modified: Option<SystemTime>,
    wanted: Wanted,
    facts: Facts,
}

#[derive(Default)]
pub(crate) struct ColumnFacts {
    known: HashMap<PathBuf, Known>,
    queue: Vec<(PathBuf, Option<SystemTime>, bool)>,
    wanted: Wanted,
    task: Option<Task<Read>>,
    batch: Wanted,
    /// Paths in the running batch, so a failed batch is not retried forever.
    in_flight: Vec<(PathBuf, Option<SystemTime>)>,
}

impl ColumnFacts {
    /// What is known about `path`; queues a read when it is missing, stale or lacks a detail.
    pub(crate) fn get(
        &mut self,
        path: &Path,
        modified: Option<SystemTime>,
        is_dir: bool,
        wanted: Wanted,
    ) -> Option<&Facts> {
        self.wanted = wanted;
        let fresh = self
            .known
            .get(path)
            .is_some_and(|k| k.modified == modified && k.wanted.covers(wanted));
        if !fresh && !self.queue.iter().any(|(p, ..)| p == path) {
            self.queue.push((path.to_path_buf(), modified, is_dir));
        }
        self.known.get(path).map(|k| &k.facts)
    }

    /// Takes a finished batch and starts the next one; returns a failure to report.
    pub(crate) fn pump(&mut self, wake: &Wake) -> Option<String> {
        let mut failure = None;
        if let Some(task) = &mut self.task
            && let Some(result) = task.try_take()
        {
            self.task = None;
            let in_flight = std::mem::take(&mut self.in_flight);
            match result {
                Ok(read) => {
                    if self.known.len() + read.len() > LIMIT {
                        self.known.clear();
                    }
                    for (path, modified, facts) in read {
                        let wanted = self.batch;
                        self.known.insert(
                            path,
                            Known {
                                modified,
                                wanted,
                                facts,
                            },
                        );
                    }
                }
                Err(error) => {
                    let wanted = self.batch;
                    for (path, modified) in in_flight {
                        let facts = Facts::default();
                        self.known.insert(
                            path,
                            Known {
                                modified,
                                wanted,
                                facts,
                            },
                        );
                    }
                    failure = Some(format!(
                        "Couldn't read file details for the Details columns: {error}"
                    ))
                }
            }
        }
        let wanted = self.wanted;
        let known = &self.known;
        self.queue.retain(|(path, modified, _)| {
            !known
                .get(path)
                .is_some_and(|k| k.modified == *modified && k.wanted.covers(wanted))
        });
        if self.task.is_none() && !self.queue.is_empty() && self.wanted.any() {
            // Newest requests first: they are the rows on screen now.
            let take = self.queue.len().min(BATCH);
            let batch: Vec<_> = self.queue.drain(self.queue.len() - take..).collect();
            self.queue.clear();
            self.batch = wanted;
            self.in_flight = batch.iter().map(|(p, m, _)| (p.clone(), *m)).collect();
            let cancel = CancelToken::default();
            let worker = cancel.clone();
            match tasks::spawn("column-facts", wake, cancel, move || {
                batch
                    .into_iter()
                    .take_while(|_| !worker.is_cancelled())
                    .map(|(path, modified, is_dir)| {
                        let facts = read(&path, is_dir, wanted);
                        (path, modified, facts)
                    })
                    .collect()
            }) {
                Ok(task) => self.task = Some(task),
                Err(error) => {
                    failure = Some(format!("Couldn't start reading file details: {error}"))
                }
            }
        } else if !self.wanted.any() {
            self.queue.clear();
        }
        failure
    }
}

fn read(path: &Path, is_dir: bool, wanted: Wanted) -> Facts {
    let mut facts = Facts::default();
    if wanted.times
        && let Ok(meta) = std::fs::symlink_metadata(path)
    {
        facts.created = meta.created().ok();
        facts.accessed = meta.accessed().ok();
    }
    if wanted.owner {
        facts.owner = lucis_rover_platform::fs::properties::owner(path);
    }
    if wanted.media && !is_dir {
        (facts.dimensions, facts.length) = lucis_rover_platform::media::dimensions_and_length(path);
    }
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(facts: &mut ColumnFacts, wake: &Wake) {
        for _ in 0..500 {
            assert_eq!(facts.pump(wake), None);
            if facts.task.is_none() && facts.queue.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("column facts never settled");
    }

    #[test]
    fn reads_requested_details_once_and_rereads_when_more_are_wanted_or_the_file_changed() {
        let dir = std::env::temp_dir().join(format!("lucis-column-facts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        let file = dir.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let wake = Wake::new(|_| {});
        let mut facts = ColumnFacts::default();
        let times = Wanted {
            times: true,
            ..Wanted::default()
        };
        assert!(facts.get(&file, None, false, times).is_none());
        settle(&mut facts, &wake);
        let got = facts.get(&file, None, false, times).cloned().unwrap();
        assert!(got.created.is_some() && got.accessed.is_some());
        assert!(facts.queue.is_empty(), "a fresh entry is not queued again");

        let more = Wanted {
            owner: true,
            ..times
        };
        facts.get(&file, None, false, more);
        assert_eq!(facts.queue.len(), 1, "a newly wanted detail re-reads");
        settle(&mut facts, &wake);
        let changed = Some(SystemTime::now());
        facts.get(&file, changed, false, more);
        assert_eq!(facts.queue.len(), 1, "a changed file re-reads");
    }
}
