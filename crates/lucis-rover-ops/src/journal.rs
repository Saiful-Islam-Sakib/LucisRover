use crate::{exec::Report, step::Step};
use serde::{Deserialize, Serialize};

/// The most `Limits::bytes` may be: saved history stays well inside the app's 64 MiB limit for
/// `journal.json`; past it the file can't be saved and closing pauses.
pub const MAX_BYTES: usize = 48 * 1024 * 1024;

/// How much undo history to keep. The oldest entries go first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub entries: usize,
    /// Saved size in bytes, at most [`MAX_BYTES`].
    pub bytes: usize,
    /// Entries older than this many seconds are dropped; `None` keeps them however old.
    pub max_age: Option<u64>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: 200,
            bytes: 32 * 1024 * 1024,
            max_age: Some(30 * 24 * 60 * 60),
        }
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn merged_inverse(report: &Report, previous: &mut Vec<Step>) -> Vec<Step> {
    let mut inverse = report.undo.clone();
    inverse.extend(
        std::mem::take(previous)
            .into_iter()
            .filter_map(|step| match step {
                Step::TrashOwned(mut files) => {
                    files.retain(|file| !report.superseded_copies.contains(file));
                    (!files.is_empty()).then_some(Step::TrashOwned(files))
                }
                Step::UnlinkOwned(file) if report.superseded_copies.contains(&file) => None,
                other => Some(other),
            }),
    );
    inverse
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    Undo,
    Redo,
}

/// One completed operation and how to reverse it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: u64,
    /// Seconds since the Unix epoch.
    pub time: u64,
    /// What happened, e.g. "Moved 3 items to Recycle Bin".
    pub label: String,
    /// Remaining Undo work, or confirmed inverses accumulated during a partial Redo.
    pub undo: Vec<Step>,
    pub undoable: bool,
    pub undone: bool,
    /// Confirmed Undo inverses, or remaining work during Redo. New changes end completed redo chains.
    #[serde(default)]
    pub redo: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    partial: Option<Direction>,
}

impl Entry {
    fn steps(&self, direction: Direction) -> &[Step] {
        match direction {
            Direction::Undo => &self.undo,
            Direction::Redo => &self.redo,
        }
    }

    /// Path-only destructive history cannot establish ownership of today's pathname occupants.
    pub fn replay_block_reason(&self, direction: Direction) -> Option<&'static str> {
        self.steps(direction)
            .iter()
            .any(|step| {
                !matches!(
                    step,
                    Step::MkDir(_)
                        | Step::MoveOwned { .. }
                        | Step::FinishMove { .. }
                        | Step::RemoveDirOwnedIfEmpty(_)
                        | Step::TrashOwned(_)
                        | Step::Restore(_)
                        | Step::MakeLink { .. }
                        | Step::UnlinkOwned(_)
                        | Step::RestoreLink { .. }
                )
            })
            .then_some(
                "Undo/Redo is blocked for unverified path-only targets. History is retained; use a new file operation.",
            )
    }
}

/// An owned history snapshot retained while its filesystem operation is running.
pub struct Pending {
    entry: Entry,
    direction: Direction,
}

impl Pending {
    pub fn entry(&self) -> &Entry {
        &self.entry
    }

    pub fn direction(&self) -> Direction {
        self.direction
    }

    pub fn steps(&self) -> &[Step] {
        self.entry.steps(self.direction)
    }
}

pub struct Completion {
    pub undo: Option<u64>,
    pub recovered: bool,
}

/// History of file operations, newest last. Persisted by the app so undo survives restarts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub entries: Vec<Entry>,
    next_id: u64,
    #[serde(skip)]
    limits: Limits,
}

/// Limits aren't saved, so they don't make two histories differ.
impl PartialEq for Journal {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries && self.next_id == other.next_id
    }
}

impl Eq for Journal {}

impl Journal {
    pub fn validated(self) -> Result<Self, String> {
        let mut ids = std::collections::HashSet::with_capacity(self.entries.len());
        if self.next_id == u64::MAX
            || self
                .entries
                .iter()
                .any(|entry| entry.id == 0 || entry.id > self.next_id || !ids.insert(entry.id))
        {
            return Err(
                "The saved operation history has invalid or exhausted identifiers; the original file was retained."
                    .into(),
            );
        }
        Ok(self)
    }

    /// Records a finished job. Returns its id, or `None` when nothing changed.
    pub fn record(&mut self, label: String, report: &Report) -> Option<u64> {
        if report.done == 0 && report.undo.is_empty() && !report.irreversible {
            return None;
        }
        // A new change ends the redo chain, as in any editor.
        for e in &mut self.entries {
            // An unfinished Undo still needs all of its confirmed inverse when it completes.
            if e.partial == Some(Direction::Undo) {
                continue;
            }
            if e.partial == Some(Direction::Redo) && (!e.undo.is_empty() || !e.undoable) {
                e.undone = false;
            }
            e.redo.clear();
            e.partial = None;
        }
        self.next_id += 1;
        let time = now();
        self.entries.push(Entry {
            id: self.next_id,
            time,
            label,
            undo: report.undo.clone(),
            undoable: report.undoable,
            undone: false,
            redo: Vec::new(),
            partial: None,
        });
        self.enforce(time);
        Some(self.next_id)
    }

    /// Applies new limits; returns whether entries were dropped, so the caller saves.
    pub fn set_limits(&mut self, limits: Limits) -> bool {
        self.limits = Limits {
            entries: limits.entries.max(1),
            bytes: limits.bytes.min(MAX_BYTES),
            ..limits
        };
        let before = self.entries.clone();
        self.enforce(now());
        self.entries != before
    }

    fn enforce(&mut self, now: u64) {
        if let Some(age) = self.limits.max_age {
            let cutoff = now.saturating_sub(age);
            // Keep the newest entry so the latest operation can always be undone.
            let old = self.entries.iter().take_while(|e| e.time < cutoff).count();
            self.entries
                .drain(..old.min(self.entries.len().saturating_sub(1)));
        }
        self.trim();
        self.trim_bytes(self.limits.bytes);
    }

    /// Drops the oldest entries until the saved history fits in `budget` bytes. A newest entry
    /// too large on its own stays listed but can't be undone.
    fn trim_bytes(&mut self, budget: usize) {
        // Indented like the saved file; nesting in the list adds a little more, inside the margin.
        let size = |e: &Entry| serde_json::to_vec_pretty(e).map_or(usize::MAX, |b| b.len());
        let mut sizes: Vec<usize> = self.entries.iter().map(size).collect();
        let mut total = sizes.iter().fold(0usize, |a, &b| a.saturating_add(b));
        while total > budget && self.entries.len() > 1 {
            total -= sizes.remove(0);
            self.entries.remove(0);
        }
        if total > budget
            && let Some(last) = self.entries.last_mut()
        {
            last.undo.clear();
            last.redo.clear();
            last.undoable = false;
            last.label.push_str(" (too large to undo)");
        }
    }

    fn trim(&mut self) {
        if self.entries.len() > self.limits.entries {
            let excess = self.entries.len() - self.limits.entries;
            self.entries.drain(..excess);
        }
    }

    pub fn prepare_undo(&self, id: u64) -> Option<Pending> {
        self.next_undo()
            .filter(|entry| entry.id == id)
            .map(|entry| Pending {
                entry: entry.clone(),
                direction: Direction::Undo,
            })
    }

    pub fn prepare_redo(&self) -> Option<Pending> {
        self.next_redo().map(|entry| Pending {
            entry: entry.clone(),
            direction: Direction::Redo,
        })
    }

    /// Applies a retained outcome even if newer completions evicted its original entry.
    pub fn finish(&mut self, pending: Pending, report: &Report) -> Completion {
        let Pending { entry, direction } = pending;
        let id = entry.id;
        let recovered = if let Some(index) = self.entries.iter().position(|entry| entry.id == id) {
            self.entries[index] = entry;
            false
        } else {
            self.next_id = self.next_id.max(id);
            self.entries.push(entry);
            self.trim();
            true
        };
        let undo = match direction {
            Direction::Undo => {
                self.finish_undo(id, report);
                None
            }
            Direction::Redo => self.finish_redo(id, report).then_some(id),
        };
        Completion { undo, recovered }
    }

    /// The most recent entry that hasn't been undone, if it can be undone.
    pub fn next_undo(&self) -> Option<&Entry> {
        self.candidate(Direction::Undo)
            .filter(|entry| entry.undoable && entry.replay_block_reason(Direction::Undo).is_none())
    }

    fn candidate(&self, direction: Direction) -> Option<&Entry> {
        match direction {
            Direction::Undo => {
                if self
                    .entries
                    .iter()
                    .any(|entry| entry.partial == Some(Direction::Redo))
                {
                    return None;
                }
                self.entries.iter().rev().find(|entry| !entry.undone)
            }
            Direction::Redo => {
                let live = self.entries.iter().rposition(|entry| !entry.undone);
                self.entries.get(live.map_or(0, |index| index + 1))
            }
        }
    }

    pub fn replay_block_reason(&self, direction: Direction) -> Option<&'static str> {
        self.candidate(direction)
            .filter(|entry| entry.undoable)?
            .replay_block_reason(direction)
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Marks an entry undone. `redo` is the undo run's own inverse (empty if it has none).
    pub fn mark_undone(&mut self, id: u64, redo: Vec<Step>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.undone = true;
            e.redo = redo;
            e.partial = None;
        }
    }

    /// Retains confirmed inverses and remaining work, including failed or cancelled attempts.
    pub(crate) fn finish_undo(&mut self, id: u64, report: &Report) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            if entry.partial != Some(Direction::Undo) {
                entry.redo.clear();
            }
            entry.redo = merged_inverse(report, &mut entry.redo);
            entry.undo = report.remaining.clone();
            entry.undoable &= !report.irreversible;
            entry.undone = entry.undo.is_empty() && !report.irreversible;
            entry.partial = (!entry.undone).then_some(Direction::Undo);
        }
    }

    /// The oldest undone entry right after the last live one, if it can be redone.
    pub fn next_redo(&self) -> Option<&Entry> {
        self.candidate(Direction::Redo).filter(|entry| {
            entry.undoable
                && !entry.redo.is_empty()
                && entry.replay_block_reason(Direction::Redo).is_none()
        })
    }

    /// Marks a redone entry live again; `undo` reverses the redo run.
    pub fn mark_redone(&mut self, id: u64, undo: Vec<Step>, undoable: bool) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.undone = false;
            e.redo.clear();
            e.undo = undo;
            e.undoable = undoable;
            e.partial = None;
        }
    }

    /// Returns whether the completed redo can be offered as Undo.
    pub(crate) fn finish_redo(&mut self, id: u64, report: &Report) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) else {
            return false;
        };
        if entry.partial != Some(Direction::Redo) {
            entry.undo.clear();
        }
        entry.undo = merged_inverse(report, &mut entry.undo);
        entry.redo = report.remaining.clone();
        entry.undoable &= !report.irreversible;
        entry.undone = !entry.redo.is_empty();
        entry.partial = entry.undone.then_some(Direction::Redo);
        if !entry.undone {
            entry.undoable &= !entry.undo.is_empty();
        }
        !entry.undone && entry.undoable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_only_history_cannot_be_automatically_replayed_after_restart() {
        let unsafe_steps = [
            Step::Move {
                src: "current".into(),
                dst: "previous".into(),
                size: 3,
            },
            Step::Trash(vec!["current".into()]),
            Step::RemoveDirIfEmpty("current".into()),
            Step::Unlink("current".into()),
            Step::Delete("current".into()),
            Step::Copy {
                src: "current".into(),
                dst: "previous".into(),
                size: 3,
            },
            Step::Link {
                src: "current".into(),
                dst: "previous".into(),
            },
        ];
        for step in unsafe_steps {
            for redo in [false, true] {
                let steps = vec![Step::MkDir("unstarted first step".into()), step.clone()];
                let legacy = serde_json::json!({
                    "entries": [{
                        "id": 1,
                        "time": 0,
                        "label": "Legacy operation",
                        "undo": if redo { Vec::new() } else { steps.clone() },
                        "undoable": true,
                        "undone": redo,
                        "redo": if redo { steps.clone() } else { Vec::new() }
                    }],
                    "next_id": 1
                });
                let journal: Journal = serde_json::from_value(legacy).unwrap();
                let journal = journal
                    .validated()
                    .expect("legacy history must remain readable");
                let original = journal.clone();
                let pending = if redo {
                    journal.prepare_redo()
                } else {
                    journal.prepare_undo(1)
                };
                assert!(
                    pending.is_none(),
                    "unverified history became an executable request: {step:?}, redo={redo}"
                );
                let direction = if redo {
                    Direction::Redo
                } else {
                    Direction::Undo
                };
                assert!(journal.replay_block_reason(direction).is_some());
                assert!(journal.next_undo().is_none() && journal.next_redo().is_none());
                let restarted: Journal =
                    serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
                assert_eq!(
                    restarted, original,
                    "the legacy record was changed or discarded"
                );
            }
        }
    }

    #[test]
    fn newer_guarded_history_remains_available_above_an_unverified_replay_barrier() {
        let mut journal = Journal::default();
        let legacy = journal
            .record(
                "Legacy copy".into(),
                &Report {
                    done: 1,
                    undoable: true,
                    undo: vec![Step::Trash(vec!["old output".into()])],
                    ..Report::default()
                },
            )
            .unwrap();
        let original = journal.get(legacy).unwrap().clone();
        let current = journal
            .record(
                "Created guarded folder".into(),
                &Report {
                    done: 1,
                    undoable: true,
                    undo: vec![Step::RemoveDirOwnedIfEmpty(crate::step::OwnedFile {
                        path: "new folder".into(),
                        identity: lucis_rover_platform::fs::FileIdentity {
                            volume: 7,
                            file: [3; 16],
                        },
                    })],
                    ..Report::default()
                },
            )
            .unwrap();
        let current_inverse = journal.get(current).unwrap().undo.clone();
        assert!(journal.replay_block_reason(Direction::Undo).is_none());
        assert!(journal.prepare_undo(legacy).is_none());
        let pending = journal.prepare_undo(current).unwrap();
        journal.finish(
            pending,
            &Report {
                done: 1,
                undoable: true,
                undo: vec![Step::MkDir("new folder".into())],
                ..Report::default()
            },
        );
        let mut journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        assert!(
            journal.next_undo().is_none(),
            "older history became reachable"
        );
        assert!(journal.replay_block_reason(Direction::Undo).is_some());
        assert!(journal.replay_block_reason(Direction::Redo).is_none());
        let pending = journal.prepare_redo().unwrap();
        assert_eq!(pending.entry().id, current);
        journal.finish(
            pending,
            &Report {
                done: 1,
                undoable: true,
                undo: current_inverse,
                ..Report::default()
            },
        );
        assert_eq!(journal.next_undo().unwrap().id, current);
        assert_eq!(journal.get(legacy).unwrap(), &original);
    }

    #[test]
    fn restored_identifiers_must_not_reuse_live_ids_or_start_already_exhausted() {
        let mut journal = Journal::default();
        journal.record(
            "owned history".into(),
            &Report {
                done: 1,
                undoable: true,
                undo: vec![Step::MkDir("owned inverse".into())],
                ..Report::default()
            },
        );
        assert!(journal.clone().validated().is_ok());
        let mut invalid = journal.clone();
        invalid.next_id = 0;
        assert!(invalid.validated().is_err());
        let mut invalid = journal.clone();
        invalid.next_id = u64::MAX;
        assert!(invalid.validated().is_err());
        journal.entries.push(journal.entries[0].clone());
        assert!(journal.validated().is_err());
    }

    fn evict(journal: &mut Journal, id: u64) {
        for n in 0..Limits::default().entries {
            journal.record(
                format!("independent change {n}"),
                &Report {
                    done: 1,
                    undoable: true,
                    undo: vec![Step::MkDir(format!("new-{n}").into())],
                    ..Report::default()
                },
            );
        }
        assert!(journal.get(id).is_none());
    }

    #[test]
    fn pending_partial_undo_retains_prior_and_returned_inverses_after_eviction() {
        let mut journal = Journal::default();
        let id = journal
            .record(
                "original operation".into(),
                &Report {
                    done: 2,
                    undoable: true,
                    undo: vec![Step::MkDir("first".into()), Step::MkDir("second".into())],
                    ..Report::default()
                },
            )
            .unwrap();
        journal.finish_undo(
            id,
            &Report {
                done: 1,
                undoable: true,
                undo: vec![Step::MkDir("redo-first".into())],
                remaining: vec![Step::MkDir("second".into())],
                ..Report::default()
            },
        );
        let mut journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        let pending = journal.prepare_undo(id).unwrap();
        evict(&mut journal, id);
        let completion = journal.finish(
            pending,
            &Report {
                done: 1,
                undoable: true,
                undo: vec![Step::MkDir("redo-second".into())],
                ..Report::default()
            },
        );
        assert!(completion.recovered && completion.undo.is_none());
        let mut journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        let redo = journal.next_redo().unwrap();
        assert_eq!(redo.id, id);
        assert_eq!(redo.label, "original operation");
        assert_eq!(
            redo.redo,
            vec![
                Step::MkDir("redo-second".into()),
                Step::MkDir("redo-first".into()),
            ]
        );
        let next = journal
            .record(
                "later change".into(),
                &Report {
                    done: 1,
                    undoable: true,
                    undo: vec![Step::MkDir("later".into())],
                    ..Report::default()
                },
            )
            .unwrap();
        assert!(next > id);
    }

    #[test]
    fn pending_partial_redo_retains_all_inverses_after_intervening_changes_and_eviction() {
        let mut journal = Journal::default();
        let id = journal
            .record(
                "original operation".into(),
                &Report {
                    done: 2,
                    undoable: true,
                    undo: vec![Step::MkDir("first".into()), Step::MkDir("second".into())],
                    ..Report::default()
                },
            )
            .unwrap();
        journal.mark_undone(
            id,
            vec![Step::MkDir("first".into()), Step::MkDir("second".into())],
        );
        journal.finish_redo(
            id,
            &Report {
                done: 1,
                undoable: true,
                undo: vec![Step::MkDir("undo-first".into())],
                remaining: vec![Step::MkDir("second".into())],
                ..Report::default()
            },
        );
        let pending = journal.prepare_redo().unwrap();
        evict(&mut journal, id);
        let completion = journal.finish(
            pending,
            &Report {
                done: 1,
                undoable: true,
                undo: vec![Step::MkDir("undo-second".into())],
                ..Report::default()
            },
        );
        assert!(completion.recovered);
        assert_eq!(completion.undo, Some(id));
        let journal: Journal =
            serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
        let undo = journal.next_undo().unwrap();
        assert_eq!(undo.id, id);
        assert_eq!(
            undo.undo,
            vec![
                Step::MkDir("undo-second".into()),
                Step::MkDir("undo-first".into()),
            ]
        );
    }

    #[test]
    fn an_unknown_evicted_history_outcome_restores_a_persistent_replay_barrier() {
        for redo in [false, true] {
            let mut journal = Journal::default();
            let step = Step::MkDir("unconfirmed".into());
            let id = journal
                .record(
                    "original operation".into(),
                    &Report {
                        done: 1,
                        undoable: true,
                        undo: vec![step.clone()],
                        ..Report::default()
                    },
                )
                .unwrap();
            let pending = if redo {
                journal.mark_undone(id, vec![step]);
                journal.prepare_redo().unwrap()
            } else {
                journal.prepare_undo(id).unwrap()
            };
            evict(&mut journal, id);
            let completion = journal.finish(
                pending,
                &Report {
                    irreversible: true,
                    cancelled: true,
                    uncertain_paths: vec!["unconfirmed".into()],
                    ..Report::default()
                },
            );
            assert!(completion.recovered && completion.undo.is_none());
            assert!(journal.next_undo().is_none() && journal.next_redo().is_none());
            let journal: Journal =
                serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
            assert!(journal.next_undo().is_none() && journal.next_redo().is_none());
        }
    }

    #[test]
    fn unknown_undo_without_remaining_work_keeps_a_live_history_barrier() {
        let report = Report {
            done: 1,
            undoable: true,
            undo: vec![Step::MkDir("confirmed".into())],
            ..Report::default()
        };
        let mut journal = Journal::default();
        journal.record("older".into(), &report).unwrap();
        let unknown = journal.record("unconfirmed Undo".into(), &report).unwrap();
        journal.finish_undo(
            unknown,
            &Report {
                irreversible: true,
                cancelled: true,
                uncertain_paths: vec!["confirmed".into()],
                ..Report::default()
            },
        );
        assert!(
            journal.next_undo().is_none(),
            "an unknown Undo outcome exposed older history"
        );
        assert!(journal.next_redo().is_none());
        let json = serde_json::to_string(&journal).unwrap();
        let mut journal: Journal = serde_json::from_str(&json).unwrap();
        assert!(journal.next_undo().is_none() && journal.next_redo().is_none());
        let newer = journal
            .record("independent new change".into(), &report)
            .unwrap();
        assert_eq!(journal.next_undo().unwrap().id, newer);
        journal.mark_undone(newer, Vec::new());
        assert!(journal.next_undo().is_none());
    }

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
        assert_eq!(j.entries.len(), Limits::default().entries);
    }

    #[test]
    fn history_is_bounded_by_size_and_an_oversized_operation_is_kept_but_not_undoable() {
        let mut j = Journal::default();
        let big = |n: usize| Report {
            done: 1,
            undoable: true,
            undo: (0..n)
                .map(|i| Step::MkDir(format!("dir{i:06}").into()))
                .collect(),
            ..Report::default()
        };
        j.record("a".into(), &big(10));
        j.record("b".into(), &big(10));
        let one = serde_json::to_vec_pretty(&j.entries[0]).unwrap().len();
        j.trim_bytes(one + one / 2);
        assert_eq!(j.entries.len(), 1, "the oldest entry goes first");
        assert_eq!(j.entries[0].label, "b");
        j.trim_bytes(one / 2);
        let last = &j.entries[0];
        assert!(!last.undoable && last.undo.is_empty());
        assert!(last.label.ends_with("(too large to undo)"));
        assert!(j.next_undo().is_none());
    }

    #[test]
    fn limits_drop_old_and_excess_entries_but_keep_the_newest() {
        let mut j = Journal::default();
        let one = Report {
            done: 1,
            undoable: true,
            undo: vec![Step::MkDir("x".into())],
            ..Report::default()
        };
        for i in 0..5 {
            j.record(format!("{i}"), &one);
        }
        let limits = Limits::default();
        assert!(!j.set_limits(limits), "nothing to drop");
        assert!(j.set_limits(Limits {
            entries: 3,
            ..limits
        }));
        assert_eq!(j.entries.len(), 3);
        assert_eq!(j.entries[0].label, "2");
        for e in &mut j.entries {
            e.time = 0;
        }
        assert!(j.set_limits(Limits {
            max_age: Some(60),
            ..limits
        }));
        assert_eq!(j.entries.len(), 1, "the newest stays even when old");
        assert_eq!(j.entries[0].label, "4");
        assert!(!j.set_limits(Limits {
            max_age: None,
            ..limits
        }));
    }
}
