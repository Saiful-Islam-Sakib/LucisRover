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
    /// After an undo: the steps that put the change back. Empty once a newer operation runs.
    #[serde(default)]
    pub redo: Vec<Step>,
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
        // A new change ends the redo chain, as in any editor.
        for e in &mut self.entries {
            e.redo.clear();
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
            redo: Vec::new(),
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

    /// Marks an entry undone. `redo` is the undo run's own inverse (empty if it has none).
    pub fn mark_undone(&mut self, id: u64, redo: Vec<Step>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.undone = true;
            e.redo = redo;
        }
    }

    pub fn finish_undo(&mut self, id: u64, report: &Report) {
        if report.errors.is_empty() && !report.cancelled {
            let redo = if report.undoable {
                report.undo.clone()
            } else {
                Vec::new()
            };
            self.mark_undone(id, redo);
        }
    }

    /// The oldest undone entry right after the last live one, if it can be redone.
    pub fn next_redo(&self) -> Option<&Entry> {
        let live = self.entries.iter().rposition(|e| !e.undone);
        let next = live.map_or(0, |i| i + 1);
        self.entries.get(next).filter(|e| !e.redo.is_empty())
    }

    /// Marks a redone entry live again; `undo` reverses the redo run.
    pub fn mark_redone(&mut self, id: u64, undo: Vec<Step>, undoable: bool) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.undone = false;
            e.redo.clear();
            e.undo = undo;
            e.undoable = undoable;
        }
    }

    /// Returns whether the completed redo can be offered as Undo.
    pub fn finish_redo(&mut self, id: u64, report: &Report) -> bool {
        if report.errors.is_empty() && !report.cancelled {
            self.mark_redone(id, report.undo.clone(), report.undoable);
            report.undoable
        } else {
            false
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
        j.mark_undone(b, vec![Step::MkDir("y".into())]);
        assert_eq!(j.next_undo().unwrap().id, a);
        assert_eq!(j.next_redo().unwrap().id, b);
        j.mark_undone(a, vec![Step::MkDir("z".into())]);
        // Redo goes oldest first.
        assert_eq!(j.next_redo().unwrap().id, a);
        j.mark_redone(a, vec![Step::MkDir("x".into())], true);
        assert_eq!(j.next_redo().unwrap().id, b);
        assert_eq!(j.next_undo().unwrap().id, a);
        j.mark_undone(a, vec![Step::MkDir("z".into())]);
        // A newer permanent delete blocks undoing past it, and ends the redo chain.
        j.record("delete".into(), &report(false));
        assert!(j.next_undo().is_none());
        assert!(j.next_redo().is_none());
        for i in 0..300 {
            j.record(format!("{i}"), &report(true));
        }
        assert_eq!(j.entries.len(), MAX_ENTRIES);
    }
}
