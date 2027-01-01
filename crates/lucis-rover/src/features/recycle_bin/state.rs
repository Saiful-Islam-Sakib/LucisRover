//! The in-app Recycle Bin page: this user's deleted items on every fixed drive. Listing runs in a
//! background query; restoring and permanent deletion run as ordinary operation jobs.

use crate::services::tasks::{LatestQuery, Wake};
use lucis_rover_ops::step::Step;
use lucis_rover_platform::fs::recycle::list::{BinItem, Listing};
use std::{
    collections::HashSet,
    io,
    path::PathBuf,
    time::{Duration, SystemTime},
};

/// A destructive action waiting for the user's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Confirm {
    /// Permanently delete these items (by their `$I` record).
    Delete(Vec<PathBuf>),
    /// Permanently delete everything listed.
    Empty,
}

#[derive(Default)]
pub(crate) struct RecycleBin {
    query: LatestQuery<io::Result<Listing>>,
    /// Newest deletion first.
    pub(crate) items: Vec<BinItem>,
    pub(crate) loaded: bool,
    /// The whole listing failed.
    pub(crate) error: Option<String>,
    /// Drives or records that couldn't be read; the rest is still listed.
    pub(crate) warnings: Vec<String>,
    /// Selected items, by `$I` record.
    pub(crate) selected: HashSet<PathBuf>,
    anchor: Option<usize>,
    pub(crate) confirm: Option<Confirm>,
    /// An operation finished since the last listing (restore, delete, empty, recycle, undo).
    pub(crate) stale: bool,
    /// The pass the page was last drawn in, to list again each time it's opened.
    shown_pass: Option<u64>,
}

impl RecycleBin {
    /// Starts reading every drive's Recycle Bin in the background.
    pub(crate) fn refresh(&mut self, wake: &Wake) -> Option<String> {
        self.query
            .request("recycle-bin-list", wake, |cancel| {
                lucis_rover_platform::fs::recycle::list::list_all(cancel)
            })
            .err()
            .map(|e| format!("Couldn't read the Recycle Bin: {e}"))
    }

    /// Called each time the page draws: whether to list again, because this is the first visit,
    /// the page was opened again after not being shown, or an operation finished.
    pub(crate) fn wants_listing(&mut self, pass: u64) -> bool {
        let reopened = self.shown_pass.is_some_and(|shown| pass > shown + 1);
        self.shown_pass = Some(pass);
        let stale = std::mem::take(&mut self.stale);
        reopened || stale || (!self.loaded && !self.is_loading())
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.query.is_busy()
    }

    /// Takes a finished listing; returns a failure to report.
    pub(crate) fn poll(&mut self) -> Option<String> {
        let update = self.query.poll();
        let mut report = update
            .retired_error
            .map(|e| format!("Couldn't read the Recycle Bin: {e}"));
        match update.value {
            Some(Ok(Ok(listing))) => self.apply(listing),
            Some(Ok(Err(e))) => {
                self.loaded = true;
                self.error = Some(e.to_string());
            }
            Some(Err(e)) => {
                self.loaded = true;
                let message = format!("Couldn't read the Recycle Bin: {e}");
                self.error = Some(message.clone());
                report = Some(message);
            }
            None => {}
        }
        report
    }

    pub(super) fn apply(&mut self, listing: Listing) {
        let mut items = listing.items;
        items.sort_by(|a, b| b.deleted.cmp(&a.deleted).then(a.original.cmp(&b.original)));
        self.selected
            .retain(|info| items.iter().any(|item| &item.info == info));
        self.anchor = None;
        self.items = items;
        self.warnings = listing.errors;
        self.error = None;
        self.loaded = true;
    }

    /// A click on row `i`: alone, Ctrl toggles, Shift extends from the last clicked row.
    pub(crate) fn click(&mut self, i: usize, ctrl: bool, shift: bool) {
        let Some(item) = self.items.get(i) else {
            return;
        };
        if shift && let Some(anchor) = self.anchor {
            let (from, to) = (anchor.min(i), anchor.max(i));
            if !ctrl {
                self.selected.clear();
            }
            self.selected
                .extend(self.items[from..=to].iter().map(|item| item.info.clone()));
            return;
        }
        if ctrl {
            if !self.selected.remove(&item.info) {
                self.selected.insert(item.info.clone());
            }
        } else {
            self.selected.clear();
            self.selected.insert(item.info.clone());
        }
        self.anchor = Some(i);
    }

    pub(crate) fn select_all(&mut self) {
        self.selected = self.items.iter().map(|item| item.info.clone()).collect();
    }

    pub(crate) fn is_selected(&self, item: &BinItem) -> bool {
        self.selected.contains(&item.info)
    }

    /// Listed items whose record is in `infos`, in list order.
    pub(crate) fn pick(&self, infos: &[PathBuf]) -> Vec<BinItem> {
        self.items
            .iter()
            .filter(|item| infos.contains(&item.info))
            .cloned()
            .collect()
    }

    pub(crate) fn chosen(&self) -> Vec<BinItem> {
        self.items
            .iter()
            .filter(|item| self.is_selected(item))
            .cloned()
            .collect()
    }
}

/// Puts each item back where it came from; the executor picks a numbered name when something
/// new is already there, and records the restore for Undo.
pub(super) fn restore_steps(items: &[BinItem]) -> Vec<Step> {
    vec![Step::Restore(items.iter().map(BinItem::ticket).collect())]
}

/// Removes each item's data, then its record, so a failure never leaves data without a record.
pub(super) fn delete_steps(items: &[BinItem]) -> Vec<Step> {
    items
        .iter()
        .flat_map(|item| {
            [
                Step::Delete(item.data.clone()),
                Step::Delete(item.info.clone()),
            ]
        })
        .collect()
}

pub(super) fn total_size(items: &[BinItem]) -> u64 {
    items.iter().map(|item| item.size).sum()
}

/// A FILETIME (100 ns ticks since 1601) as a time; `None` before 1970 or when invalid.
pub(super) fn deleted_at(filetime: i64) -> Option<SystemTime> {
    const EPOCH_GAP: u64 = 11_644_473_600;
    let ticks = u64::try_from(filetime).ok()?;
    let secs = (ticks / 10_000_000).checked_sub(EPOCH_GAP)?;
    let nanos = (ticks % 10_000_000) * 100;
    SystemTime::UNIX_EPOCH.checked_add(Duration::new(secs, nanos as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, deleted: i64, size: u64) -> BinItem {
        BinItem {
            original: PathBuf::from(format!(r"C:\data\{name}")),
            deleted,
            size,
            is_dir: false,
            info: PathBuf::from(format!(r"C:\$Recycle.Bin\S-1\$I{name}")),
            data: PathBuf::from(format!(r"C:\$Recycle.Bin\S-1\$R{name}")),
        }
    }

    fn bin(items: Vec<BinItem>) -> RecycleBin {
        let mut bin = RecycleBin::default();
        bin.apply(Listing {
            items,
            errors: vec!["D:: denied".into()],
        });
        bin
    }

    #[test]
    fn listing_is_newest_first_and_keeps_only_surviving_selection() {
        let mut b = bin(vec![item("a", 1, 10), item("b", 3, 20), item("c", 2, 30)]);
        let names: Vec<_> = b.items.iter().map(|i| i.original.clone()).collect();
        assert_eq!(
            names,
            [r"C:\data\b", r"C:\data\c", r"C:\data\a"].map(PathBuf::from)
        );
        assert_eq!(b.warnings, ["D:: denied"]);
        b.select_all();
        b.apply(Listing {
            items: vec![item("a", 1, 10)],
            errors: Vec::new(),
        });
        assert_eq!(b.selected.len(), 1);
        assert!(b.warnings.is_empty() && b.loaded && b.error.is_none());
    }

    #[test]
    fn lists_on_first_visit_reopen_and_after_operations() {
        let mut bin = RecycleBin::default();
        assert!(bin.wants_listing(10), "first visit");
        bin.loaded = true;
        assert!(!bin.wants_listing(11), "still shown");
        assert!(!bin.wants_listing(11), "second pane in the same pass");
        assert!(bin.wants_listing(20), "opened again after not being shown");
        bin.stale = true;
        assert!(bin.wants_listing(21), "an operation finished");
        assert!(!bin.wants_listing(22));
    }

    #[test]
    fn clicks_select_toggle_and_extend() {
        let mut b = bin(vec![
            item("a", 4, 1),
            item("b", 3, 1),
            item("c", 2, 1),
            item("d", 1, 1),
        ]);
        b.click(0, false, false);
        b.click(2, false, true);
        assert_eq!(b.chosen().len(), 3);
        b.click(1, true, false);
        assert_eq!(b.chosen().len(), 2);
        b.click(3, false, false);
        let chosen = b.chosen();
        assert_eq!(chosen.len(), 1);
        assert_eq!(chosen[0].original, PathBuf::from(r"C:\data\d"));
        b.click(9, false, false);
        assert_eq!(b.chosen().len(), 1);
    }

    #[test]
    fn steps_restore_by_ticket_and_delete_data_before_record() {
        let items = vec![item("a", 1, 5), item("b", 2, 7)];
        assert_eq!(total_size(&items), 12);
        let Step::Restore(tickets) = &restore_steps(&items)[0] else {
            panic!("expected one restore step");
        };
        assert_eq!(tickets[1].original, items[1].original);
        assert_eq!(tickets[1].handle, items[1].info);
        assert_eq!(
            delete_steps(&items[..1]),
            [
                Step::Delete(items[0].data.clone()),
                Step::Delete(items[0].info.clone())
            ]
        );
    }

    #[test]
    fn filetimes_convert_to_system_time() {
        // 2023-11-14 22:13:20 UTC.
        let ft = (1_700_000_000i64 + 11_644_473_600) * 10_000_000 + 5;
        let t = deleted_at(ft).unwrap();
        assert_eq!(
            t.duration_since(SystemTime::UNIX_EPOCH).unwrap(),
            Duration::new(1_700_000_000, 500)
        );
        assert!(deleted_at(-1).is_none());
        assert!(deleted_at(0).is_none());
    }
}
