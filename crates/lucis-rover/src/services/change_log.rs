//! Bounded native-path revisions shared by name and content maintenance.

use lucis_rover_ops::names::is_within;
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_PATHS: usize = 10_000;
const MAX_BATCHES: usize = 64;
static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

pub(crate) type Revision = (u64, u64);

pub(super) fn next_epoch() -> Result<u64, String> {
    NEXT_EPOCH
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| "Search-source revision IDs are exhausted.".into())
}

pub(super) fn next_revision(current: Revision) -> Result<Revision, String> {
    match (current.0, current.1.checked_add(1)) {
        (0, _) | (_, None) => Ok((next_epoch()?, 1)),
        (epoch, Some(sequence)) => Ok((epoch, sequence)),
    }
}

pub(crate) enum ChangedPaths {
    All,
    Paths(HashSet<PathBuf>),
}

impl ChangedPaths {
    pub fn affects(&self, root: &Path) -> bool {
        match self {
            Self::All => true,
            Self::Paths(paths) => paths
                .iter()
                .any(|path| is_within(path, root) || is_within(root, path)),
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Paths(paths) if paths.is_empty())
    }
}

#[derive(Default)]
pub(super) struct PendingPaths {
    paths: HashSet<PathBuf>,
    bytes: usize,
    all: bool,
}

impl PendingPaths {
    pub fn insert(&mut self, path: PathBuf) -> bool {
        if self.all || self.paths.contains(&path) {
            return true;
        }
        let bytes = path.as_os_str().as_encoded_bytes().len();
        if self.paths.len() == MAX_PATHS || bytes > MAX_BYTES - self.bytes {
            self.invalidate_all();
            return false;
        }
        self.bytes += bytes;
        self.paths.insert(path);
        true
    }

    pub fn invalidate_all(&mut self) {
        self.paths.clear();
        self.bytes = 0;
        self.all = true;
    }

    pub fn is_empty(&self) -> bool {
        !self.all && self.paths.is_empty()
    }
}

struct Batch {
    revision: Revision,
    paths: PendingPaths,
}

#[derive(Default)]
pub(super) struct History {
    batches: VecDeque<Batch>,
    paths: usize,
    bytes: usize,
    dropped: bool,
}

impl History {
    pub fn record(&mut self, revision: Revision, paths: PendingPaths) {
        self.paths += paths.paths.len();
        self.bytes += paths.bytes;
        self.batches.push_back(Batch { revision, paths });
        while self.batches.len() > MAX_BATCHES || self.paths > MAX_PATHS || self.bytes > MAX_BYTES {
            let Some(batch) = self.batches.pop_front() else {
                break;
            };
            self.paths -= batch.paths.paths.len();
            self.bytes -= batch.paths.bytes;
            self.dropped = true;
        }
    }

    pub fn since(&self, previous: Option<Revision>, current: Revision) -> ChangedPaths {
        let mut sequence = previous.map(|revision| revision.1);
        if let Some(previous) = previous {
            if previous == current {
                return ChangedPaths::Paths(HashSet::new());
            }
            if previous.0 != current.0 || previous.1 > current.1 {
                return ChangedPaths::All;
            }
        } else if self.dropped {
            return ChangedPaths::All;
        }
        let mut paths = HashSet::new();
        for batch in &self.batches {
            if previous.is_some_and(|previous| {
                batch.revision.0 != current.0 || batch.revision.1 <= previous.1
            }) {
                continue;
            }
            if batch.paths.all
                || sequence.is_some_and(|sequence| batch.revision.1 != sequence.wrapping_add(1))
            {
                return ChangedPaths::All;
            }
            sequence = previous.map(|_| batch.revision.1);
            paths.extend(batch.paths.paths.iter().cloned());
        }
        if previous.is_some() && sequence != Some(current.1) {
            ChangedPaths::All
        } else {
            ChangedPaths::Paths(paths)
        }
    }
}

#[cfg(test)]
mod tests;
