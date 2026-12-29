//! Page navigation and background row counting for a CSV/TSV Quick Look table.

use std::{collections::BTreeMap, sync::Arc};

use crate::services::{
    preview::table::{Count, PAGE_SIZES, Page, Progress, Table},
    tasks::{self, CancelToken, Task},
    wake::Wake,
};

pub(in crate::features::preview) struct Session {
    table: Table,
    pub(super) raw: bool,
    pub(in crate::features::preview) size: usize,
    pub(super) page: Page,
    /// Row start offsets learned from page reads; the count's index lives in progress.
    positions: BTreeMap<u64, u64>,
    progress: Arc<Progress>,
    /// Text of the page box; applied on Enter.
    pub(super) page_input: String,
    pub(super) copied: Option<std::time::Instant>,
    loading: Option<(u64, Task<Result<Page, String>>)>,
    count: Counting,
    pub(super) error: Option<String>,
    /// Column widths and header choice; empty widths are measured from the first page shown.
    pub(super) layout: crate::settings::TableLayout,
    /// Set when the user changed `layout`, so it is remembered for this file.
    pub(super) layout_changed: bool,
    /// The file's first row, used as column names when `layout.header` is on.
    pub(super) header_row: Option<Vec<String>>,
    pub(super) layout_loaded: bool,
}

enum Counting {
    Running(Task<Result<Count, String>>),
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
        let header_row = (page.first == 0)
            .then(|| page.rows.first().cloned())
            .flatten();
        let mut positions = BTreeMap::from([(0, table.start)]);
        if let Some(next) = page.next {
            positions.insert(page.first + page.rows.len() as u64, next);
        }
        let progress = Arc::new(Progress::default());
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
            progress,
            page_input: "1".into(),
            copied: None,
            loading: None,
            count: match count {
                Ok(task) => Counting::Running(task),
                Err(error) => Counting::Failed(error.to_string()),
            },
            error: None,
            layout: crate::settings::TableLayout::default(),
            layout_changed: false,
            header_row,
            layout_loaded: false,
        }
    }

    pub(in crate::features::preview) fn busy(&self) -> bool {
        self.loading.is_some() || matches!(self.count, Counting::Running(..))
    }

    pub(super) fn delimiter(&self) -> &'static str {
        self.table.delimiter_name()
    }

    pub(super) fn total(&self) -> Total {
        match &self.count {
            Counting::Running(_) => Total::Counting(self.progress.rows()),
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

    /// Total pages, once the count has finished.
    pub(super) fn pages(&self) -> Option<u64> {
        match self.count {
            Counting::Done { rows, .. } => Some(rows.div_ceil(self.size as u64).max(1)),
            _ => None,
        }
    }

    /// Pages that can be opened now: every page the count has reached, plus the next one.
    pub(super) fn reachable(&self) -> u64 {
        self.pages().unwrap_or_else(|| {
            let counted = self.progress.rows().div_ceil(self.size as u64);
            counted.max(self.index() + 1 + u64::from(self.page.more))
        })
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
        let page = page.min(self.reachable() - 1);
        let first = page * self.size as u64;
        if self.loading.as_ref().is_some_and(|(at, _)| *at == first)
            || (self.loading.is_none()
                && first == self.page.first
                && self.page.rows.len() == self.size)
        {
            return;
        }
        let learned = self
            .positions
            .range(..=first)
            .next_back()
            .map(|(r, o)| (*r, *o));
        let (row, offset) = learned
            .into_iter()
            .chain(self.progress.position(first))
            .max()
            .unwrap_or((0, self.table.start));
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
        if let Counting::Running(task) = &mut self.count
            && let Some(result) = task.try_take()
        {
            self.count = match result.map_err(|e| e.to_string()).and_then(|count| count) {
                Ok(count) => Counting::Done {
                    rows: count.rows,
                    approximate: count.approximate,
                },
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
    #[test]
    fn without_a_count_pages_advance_one_at_a_time_from_learned_positions() {
        let dir = Fixture(std::env::temp_dir().join(format!(
            "lucis-table-uncounted-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
        std::fs::create_dir(&dir.0).unwrap();
        let path = dir.0.join("rows.csv");
        let text: String = (0..50).map(|n| format!("{n},x\n")).collect();
        std::fs::write(&path, text).unwrap();

        let wake = Wake::new(|_| {});
        let table = Table::open(&path).unwrap();
        let first = table
            .page((0, table.start), 0, 20, &CancelToken::default())
            .unwrap();
        let mut session = Session::new(table, first, 20, &wake);
        session.count = Counting::Failed("unavailable".into());
        session.progress = Arc::new(Progress::default());
        assert_eq!((session.pages(), session.reachable()), (None, 2));

        session.go(u64::MAX, &wake);
        settle(&mut session);
        assert_eq!(session.page.first, 20);
        assert_eq!(session.reachable(), 3);
        session.go(u64::MAX, &wake);
        settle(&mut session);
        assert_eq!(session.page.first, 40);
        assert_eq!(session.page.rows.len(), 10);
        assert_eq!(session.page.rows[0], ["40", "x"]);
        assert!(!session.has_next());
        assert_eq!(session.reachable(), 3);
        assert!(matches!(session.total(), Total::Failed(_)));
    }
}
