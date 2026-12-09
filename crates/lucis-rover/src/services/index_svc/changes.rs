use super::{HashSet, PathBuf, VecDeque};

pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_BATCHES: usize = 64;

pub(crate) type Revision = (u64, u64);

pub(crate) enum ChangedPaths {
    All,
    Paths(HashSet<PathBuf>),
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
        if self.paths.len() == super::MAX_DIRTY || bytes > MAX_BYTES - self.bytes {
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
        while self.batches.len() > MAX_BATCHES
            || self.paths > super::MAX_DIRTY
            || self.bytes > MAX_BYTES
        {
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
