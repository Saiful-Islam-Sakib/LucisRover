use crate::{exec::Report, step::Step};
use serde::{Deserialize, Serialize};

const MAX_ENTRIES: usize = 200;

/// One completed operation and how to reverse it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    /// Seconds since the Unix epoch.
    pub time: u64,
    /// What happened, e.g. "Moved 3 items to Recycle Bin".
    pub label: String,
    pub undo: Vec<Step>,
    pub undoable: bool,
    pub undone: bool,
}

/// History of file operations, newest last. Persisted by the app so undo survives restarts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Journal {
    pub entries: Vec<Entry>,
    next_id: u64,
}

impl Journal {
    /// Records a finished job. Returns its id, or `None` when nothing changed.
    pub fn record(&mut self, label: String, report: &Report) -> Option<u64> {
        if report.done == 0 {
            return None;
        }
        self.next_id += 1;
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.entries.push(Entry {
            id: self.next_id,
            time,
            label,
            undo: report.undo.clone(),
            undoable: report.undoable,
            undone: false,
        });
        if self.entries.len() > MAX_ENTRIES {
            let excess = self.entries.len() - MAX_ENTRIES;
            self.entries.drain(..excess);
        }
        Some(self.next_id)
    }

    /// The most recent entry that hasn't been undone, if it can be undone.
    pub fn next_undo(&self) -> Option<&Entry> {
        self.entries
            .iter()
            .rev()
            .find(|e| !e.undone)
            .filter(|e| e.undoable)
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn mark_undone(&mut self, id: u64) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.undone = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_order_and_limits() {
        let mut j = Journal::default();
        let report = |undoable| Report {
            done: 1,
            undoable,
            undo: vec![Step::MkDir("x".into())],
            ..Report::default()
        };
        assert_eq!(j.record("nothing".into(), &Report::default()), None);
        let a = j.record("a".into(), &report(true)).unwrap();
        let b = j.record("b".into(), &report(true)).unwrap();
        assert_eq!(j.next_undo().unwrap().id, b);
        j.mark_undone(b);
        assert_eq!(j.next_undo().unwrap().id, a);
        // A newer permanent delete blocks undoing past it.
        j.record("delete".into(), &report(false));
        assert!(j.next_undo().is_none());
        for i in 0..300 {
            j.record(format!("{i}"), &report(true));
        }
        assert_eq!(j.entries.len(), MAX_ENTRIES);
    }
}
