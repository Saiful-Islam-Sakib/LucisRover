//! Page navigation and background row counting for a CSV/TSV Quick Look table.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::services::{
    preview::table::{Count, PAGE_SIZES, Page, Table},
    tasks::{self, CancelToken, Task},
    wake::Wake,
};

pub(in crate::features::preview) struct Session {
    table: Table,
    pub(super) raw: bool,
    pub(in crate::features::preview) size: usize,
    pub(super) page: Page,
    /// Known row start offsets: the data start, page ends and the finished count's index.
    positions: BTreeMap<u64, u64>,
    loading: Option<(u64, Task<Result<Page, String>>)>,
    count: Counting,
    pub(super) error: Option<String>,
}

enum Counting {
    Running(Task<Result<Count, String>>, Arc<AtomicU64>),
    Done { rows: u64, approximate: bool },
    Failed(String),
}

pub(super) enum Total {
    Counting(u64),
    Known { rows: u64, approximate: bool },
    Failed(String),
}

impl Session {
    pub(in crate::features::preview) fn new(
        table: Table,
        page: Page,
        size: usize,
        wake: &Wake,
    ) -> Self {
        let mut positions = BTreeMap::from([(0, table.start)]);
        if let Some(next) = page.next {
            positions.insert(page.first + page.rows.len() as u64, next);
        }
        let progress = Arc::new(AtomicU64::new(0));
        let count = {
            let (table, progress) = (table.clone(), progress.clone());
            let cancel = CancelToken::default();
            let worker = cancel.clone();
            tasks::spawn("table-count", wake, cancel, move || {
                table.count(&worker, &progress)
            })
        };
        Self {
            table,
            raw: false,
            size,
            page,
            positions,
            loading: None,
            count: match count {
                Ok(task) => Counting::Running(task, progress),
                Err(error) => Counting::Failed(error.to_string()),
            },
            error: None,
        }
    }

    pub(in crate::features::preview) fn table_shown(&self) -> bool {
        !self.raw
    }

    pub(in crate::features::preview) fn busy(&self) -> bool {
        self.loading.is_some() || matches!(self.count, Counting::Running(..))
    }

    pub(super) fn delimiter(&self) -> &'static str {
        self.table.delimiter_name()
    }

    pub(super) fn total(&self) -> Total {
        match &self.count {
            Counting::Running(_, progress) => Total::Counting(progress.load(Ordering::Relaxed)),
            Counting::Done { rows, approximate } => Total::Known {
                rows: *rows,
                approximate: *approximate,
            },
            Counting::Failed(error) => Total::Failed(error.clone()),
        }
    }

    pub(super) fn index(&self) -> u64 {
        self.page.first / self.size as u64
    }

    pub(super) fn pages(&self) -> Option<u64> {
        match self.count {
            Counting::Done { rows, .. } => Some(rows.div_ceil(self.size as u64).max(1)),
            _ => None,
        }
    }

    pub(super) fn has_next(&self) -> bool {
        self.page.more
    }

    pub(super) fn loading_page(&self) -> bool {
        self.loading.is_some()
    }

    /// Changing the page size keeps the first visible row on screen.
    pub(super) fn resize(&mut self, size: usize, wake: &Wake) {
        if size == self.size || !PAGE_SIZES.contains(&size) {
            return;
        }
        let first = self.page.first;
        self.size = size;
        self.go(first / size as u64, wake);
    }

    pub(super) fn go(&mut self, page: u64, wake: &Wake) {
        let page = self.pages().map_or(page, |pages| page.min(pages - 1));
        let first = page * self.size as u64;
        if self.loading.as_ref().is_some_and(|(at, _)| *at == first)
            || (self.loading.is_none()
                && first == self.page.first
                && self.page.rows.len() == self.size)
        {
            return;
        }
        let (&row, &offset) = self
            .positions
            .range(..=first)
            .next_back()
            .unwrap_or((&0, &self.table.start));
        let table = self.table.clone();
        let size = self.size;
        let cancel = CancelToken::default();
        let worker = cancel.clone();
        match tasks::spawn("table-page", wake, cancel, move || {
            table.page((row, offset), first, size, &worker)
        }) {
            Ok(task) => self.loading = Some((first, task)),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(in crate::features::preview) fn poll(&mut self) {
        if let Some((_, task)) = &mut self.loading
            && let Some(result) = task.try_take()
        {
            self.loading = None;
            match result.map_err(|e| e.to_string()).and_then(|page| page) {
                Ok(page) => {
                    if let Some(next) = page.next {
                        self.positions
                            .insert(page.first + page.rows.len() as u64, next);
                    }
                    self.page = page;
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Counting::Running(task, _) = &mut self.count
            && let Some(result) = task.try_take()
        {
            self.count = match result.map_err(|e| e.to_string()).and_then(|count| count) {
                Ok(count) => {
                    for (i, offset) in count.index.offsets.iter().enumerate() {
                        self.positions
                            .insert(i as u64 * count.index.interval, *offset);
                    }
                    Counting::Done {
                        rows: count.rows,
                        approximate: count.approximate,
                    }
                }
                Err(error) => Counting::Failed(error),
            };
        }
    }
}

/// Formats a count with thousands separators, such as `1,234,567`.
pub(super) fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        time::{Duration, Instant, SystemTime},
    };

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn settle(session: &mut Session) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.busy() {
            assert!(Instant::now() < deadline, "table tasks timed out");
            session.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn navigation_keeps_the_first_visible_row_and_jumps_with_the_count_index() {
        let dir = Fixture(std::env::temp_dir().join(format!(
            "lucis-table-session-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
        )));
        std::fs::create_dir(&dir.0).unwrap();
        let path = dir.0.join("rows.csv");
        let text: String = (0..2_345).map(|n| format!("{n},\"line\n{n}\"\n")).collect();
        std::fs::write(&path, text).unwrap();

        let wake = Wake::new(|_| {});
        let table = Table::open(&path).unwrap();
        let first = table
            .page((0, table.start), 0, 20, &CancelToken::default())
            .unwrap();
        let mut session = Session::new(table, first, 20, &wake);
        settle(&mut session);
        assert!(matches!(
            session.total(),
            Total::Known {
                rows: 2_345,
                approximate: false
            }
        ));
        assert_eq!(session.pages(), Some(118));

        session.go(3, &wake);
        settle(&mut session);
        assert_eq!(session.page.first, 60);
        session.resize(50, &wake);
        settle(&mut session);
        assert_eq!((session.index(), session.page.first), (1, 50));

        session.go(u64::MAX, &wake);
        settle(&mut session);
        assert_eq!(session.page.first, 2_300);
        assert_eq!(session.page.rows.len(), 45);
        assert_eq!(session.page.rows[0], ["2300", "line\n2300"]);
        assert!(!session.has_next());
        assert_eq!(grouped(2_345), "2,345");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000_000), "1,000,000");
    }
}
