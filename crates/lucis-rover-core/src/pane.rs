use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::{
    entry::Entry,
    error::FsError,
    filter,
    group::{GroupBy, group_of},
    history::History,
    listing::{ListEvent, Lister, RequestId},
    path::{
        is_drive_root, is_network, is_page, is_this_pc, network, server_of, share_server, this_pc,
    },
    sort::{SortKey, SortOptions, SortSpec, compare_with},
};

const NONE: usize = usize::MAX;

#[derive(Debug, Clone)]
pub enum LoadState {
    Idle,
    Loading,
    Ready { elapsed: Duration, skipped: usize },
    Failed(FsError),
}

/// Preferences that decide which items a pane lists and in what order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewOptions {
    pub show_hidden: bool,
    /// Also list items that are both hidden and system ("protected operating system files").
    pub show_protected: bool,
    pub sort: SortOptions,
}

/// A run of consecutive view positions sharing a group header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRun {
    pub start: usize,
    pub len: usize,
    pub label: String,
}

/// One folder view: location history, listing, filter/sort, and selection.
///
/// Positions (`pos`) in the public API index the visible, sorted view.
pub struct Pane {
    lister: Lister,
    history: History,
    request: RequestId,
    state: LoadState,
    entries: Vec<Entry>,
    selected: Vec<bool>,
    view: Vec<usize>,
    view_pos: Vec<usize>,
    view_dirty: bool,
    last_rebuild: Option<Instant>,
    sort: SortSpec,
    options: ViewOptions,
    group_by: GroupBy,
    groups: Vec<GroupRun>,
    filter: String,
    cursor: Option<usize>,
    anchor: Option<usize>,
    /// A refresh of the shown folder collects its listing here and swaps it in when complete,
    /// so the visible list never empties, shows Loading or jumps while it runs.
    staged: Option<Vec<Entry>>,
    /// Scroll to the cursor once the listing completes (a new folder or newly created items).
    scroll_on_done: bool,
    pending_select: HashSet<PathBuf>,
    pending_cursor: Option<PathBuf>,
    scroll_request: bool,
    /// Showing search results (from anywhere below the current folder) instead of its listing.
    results: bool,
}

impl Pane {
    /// `wake` is called from worker threads when new results are ready.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            lister: Lister::new(wake),
            history: History::default(),
            request: 0,
            state: LoadState::Idle,
            entries: Vec::new(),
            selected: Vec::new(),
            view: Vec::new(),
            view_pos: Vec::new(),
            view_dirty: false,
            last_rebuild: None,
            sort: SortSpec::default(),
            options: ViewOptions::default(),
            group_by: GroupBy::None,
            groups: Vec::new(),
            filter: String::new(),
            cursor: None,
            anchor: None,
            staged: None,
            scroll_on_done: false,
            pending_select: HashSet::new(),
            pending_cursor: None,
            scroll_request: false,
            results: false,
        }
    }

    // ---- navigation -------------------------------------------------------

    pub fn current(&self) -> Option<&Path> {
        self.history.current()
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn state(&self) -> &LoadState {
        &self.state
    }

    /// Identifies the current directory-listing request within this pane.
    pub fn listing_generation(&self) -> RequestId {
        self.request
    }

    pub fn navigate(&mut self, path: PathBuf) {
        if self.history.navigate(path.clone()) {
            self.load(path, false, None);
        } else {
            self.refresh();
        }
    }

    /// Opens `path` and selects `select` in it once listed (column view clicks).
    pub fn navigate_selecting(&mut self, path: PathBuf, select: PathBuf) {
        if self.history.navigate(path.clone()) {
            self.load(path, false, Some(select));
        } else if let Some(pos) = self.find(&select) {
            self.cursor_to(pos, false, false);
        }
    }

    /// Goes back `steps` entries; re-selects the folder we came from when it's a child of the target.
    pub fn back(&mut self, steps: usize) {
        let from = self.current().map(Path::to_path_buf);
        if let Some(p) = self.history.go_back_by(steps).map(Path::to_path_buf) {
            self.load(p, false, from);
        }
    }

    pub fn forward(&mut self, steps: usize) {
        let from = self.current().map(Path::to_path_buf);
        if let Some(p) = self.history.go_forward_by(steps).map(Path::to_path_buf) {
            self.load(p, false, from);
        }
    }

    pub fn can_go_up(&self) -> bool {
        self.current().is_some_and(|c| {
            !is_this_pc(c)
                && !is_network(c)
                && (c.parent().is_some() || is_drive_root(c) || share_server(c).is_some())
        })
    }

    /// Goes to the parent folder; a drive's root goes up to This PC, a share's root to its
    /// computer and a computer to Network.
    pub fn up(&mut self) {
        let Some(cur) = self.current().map(Path::to_path_buf) else {
            return;
        };
        let parent = if server_of(&cur).is_some() {
            Some(network())
        } else {
            cur.parent()
                .map(Path::to_path_buf)
                .or_else(|| is_drive_root(&cur).then(this_pc))
                .or_else(|| share_server(&cur))
        };
        if let Some(parent) = parent
            && self.history.navigate(parent.clone())
        {
            self.load(parent, false, Some(cur));
        }
    }

    /// Reloads the current folder, keeping the old items on screen and the selection where possible.
    /// Does nothing while search results are shown; the searcher refreshes those.
    pub fn refresh(&mut self) {
        if self.results {
            return;
        }
        if let Some(p) = self.current().map(Path::to_path_buf) {
            self.load(p, true, None);
        }
    }

    /// Reloads and then selects `paths` (e.g. the items a copy just created), cursor on the first.
    pub fn refresh_selecting(&mut self, paths: &[PathBuf]) {
        if self.results {
            return;
        }
        let Some(p) = self.current().map(Path::to_path_buf) else {
            return;
        };
        self.load(p, true, None);
        self.pending_select = paths.iter().cloned().collect();
        self.pending_cursor = paths.first().cloned();
        self.scroll_on_done = true;
    }

    /// Position of the visible item with this path.
    pub fn find(&self, path: &Path) -> Option<usize> {
        self.view.iter().position(|&i| self.entries[i].path == path)
    }

    fn load(&mut self, path: PathBuf, keep: bool, select: Option<PathBuf>) {
        self.results = false;
        if is_page(&path) {
            // A page drawn by the app, not a folder: nothing to list.
            self.lister.cancel();
            self.request = 0;
            self.clear_entries();
            self.filter.clear();
            self.pending_select.clear();
            self.pending_cursor = None;
            self.staged = None;
            self.state = LoadState::Ready {
                elapsed: Duration::ZERO,
                skipped: 0,
            };
            return;
        }
        let background = keep && matches!(self.state, LoadState::Ready { .. });
        if background {
            if self.staged.is_none() {
                self.pending_select = self.selected_entries().map(|e| e.path.clone()).collect();
                self.pending_cursor = self.cursor.map(|i| self.entries[i].path.clone());
                self.scroll_on_done = false;
            }
            // A newer refresh restarts the collection; the shown list stays as it is.
            self.staged = Some(Vec::new());
        } else {
            self.clear_entries();
            self.filter.clear();
            self.pending_select = select.iter().cloned().collect();
            self.pending_cursor = select;
            self.staged = None;
            self.scroll_on_done = true;
        }
        match self.lister.request(path.clone()) {
            Ok(id) => {
                self.request = id;
                if !background {
                    self.state = LoadState::Loading;
                }
            }
            Err(error) => {
                self.request = 0;
                self.staged = None;
                self.apply(ListEvent::Failed {
                    id: 0,
                    error: FsError::from_io(&path, &std::io::Error::other(error)),
                });
            }
        }
    }

    fn clear_entries(&mut self) {
        self.entries.clear();
        self.selected.clear();
        self.view.clear();
        self.view_pos.clear();
        self.cursor = None;
        self.anchor = None;
        self.view_dirty = false;
    }

    /// Fills in folder sizes worked out elsewhere (`size_of` is `None` when unknown). Returns
    /// true if any changed; the view is re-sorted when its order or groups depend on size.
    pub fn set_dir_sizes(&mut self, size_of: impl Fn(&Path) -> Option<u64>) -> bool {
        let mut changed = false;
        for e in &mut self.entries {
            if e.is_dir
                && !e.is_link
                && let Some(s) = size_of(&e.path)
                && e.size != Some(s)
            {
                e.size = Some(s);
                changed = true;
            }
        }
        if changed && (self.sort.key == SortKey::Size || self.group_by == GroupBy::Size) {
            self.view_dirty = true;
        }
        changed
    }

    /// Clears the folder sizes `stale` picks (they're shown blank until worked out again).
    pub fn forget_dir_sizes(&mut self, stale: impl Fn(&Path) -> bool) {
        for e in &mut self.entries {
            if e.is_dir && e.size.is_some() && stale(&e.path) {
                e.size = None;
            }
        }
    }

    /// Applies finished background work. Returns true if anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Some(ev) = self.lister.try_recv() {
            if ev.id() == self.request {
                self.apply(ev);
                changed = true;
            }
        }
        self.update_view();
        changed
    }

    fn apply(&mut self, ev: ListEvent) {
        match ev {
            ListEvent::Batch { entries, .. } => {
                if let Some(staged) = &mut self.staged {
                    staged.extend(entries);
                } else {
                    self.push_entries(entries);
                }
            }
            ListEvent::Done {
                skipped, elapsed, ..
            } => {
                if let Some(staged) = self.staged.take() {
                    self.clear_entries();
                    self.push_entries(staged);
                }
                self.pending_select.clear();
                self.pending_cursor = None;
                self.state = LoadState::Ready { elapsed, skipped };
                self.rebuild_view();
                self.scroll_request =
                    std::mem::take(&mut self.scroll_on_done) && self.cursor.is_some();
            }
            ListEvent::Failed { error, .. } => {
                self.clear_entries();
                self.staged = None;
                self.state = LoadState::Failed(error);
            }
        }
    }

    /// Adds listed entries, restoring the selection and cursor that were asked for.
    fn push_entries(&mut self, entries: Vec<Entry>) {
        for e in entries {
            let idx = self.entries.len();
            self.selected.push(self.pending_select.contains(&e.path));
            if self.pending_cursor.as_ref() == Some(&e.path) {
                self.cursor = Some(idx);
                self.anchor = Some(idx);
            }
            self.entries.push(e);
        }
        self.view_dirty = true;
    }

    /// Whether a listing is being read, including a refresh that keeps the shown list.
    pub fn is_listing(&self) -> bool {
        matches!(self.state, LoadState::Loading) || self.staged.is_some()
    }

    /// Rebuilds the sorted view if needed; throttled while a large folder is still streaming in.
    pub fn update_view(&mut self) {
        if !self.view_dirty {
            return;
        }
        let throttled = matches!(self.state, LoadState::Loading)
            && self
                .last_rebuild
                .is_some_and(|t| t.elapsed() < Duration::from_millis(150));
        if !throttled {
            self.rebuild_view();
        }
    }

    fn rebuild_view(&mut self) {
        let filter = self.filter.to_lowercase();
        let entries = &self.entries;
        let o = self.options;
        self.view = (0..entries.len())
            .filter(|&i| shown(&entries[i], o, &filter))
            .collect();
        let (sort, by) = (self.sort, self.group_by);
        if by == GroupBy::None {
            self.view
                .sort_unstable_by(|&a, &b| compare_with(&entries[a], &entries[b], sort, o.sort));
            self.groups.clear();
        } else {
            let today = chrono::Local::now().date_naive();
            let mut keyed: Vec<_> = self
                .view
                .iter()
                .map(|&i| (group_of(&entries[i], by, today), i))
                .collect();
            keyed.sort_unstable_by(|(ga, a), (gb, b)| {
                ga.cmp(gb)
                    .then_with(|| compare_with(&entries[*a], &entries[*b], sort, o.sort))
            });
            self.groups.clear();
            for (pos, (g, _)) in keyed.iter().enumerate() {
                match self.groups.last_mut() {
                    Some(run) if run.label == g.label => run.len += 1,
                    _ => self.groups.push(GroupRun {
                        start: pos,
                        len: 1,
                        label: g.label.clone(),
                    }),
                }
            }
            self.view = keyed.into_iter().map(|(_, i)| i).collect();
        }
        self.view_pos = vec![NONE; entries.len()];
        for (pos, &i) in self.view.iter().enumerate() {
            self.view_pos[i] = pos;
        }
        // Items that are no longer visible must not stay selected, so actions never touch unseen files.
        for (i, sel) in self.selected.iter_mut().enumerate() {
            if self.view_pos[i] == NONE {
                *sel = false;
            }
        }
        if self.cursor.is_some_and(|c| self.view_pos[c] == NONE) {
            self.cursor = None;
        }
        if self.anchor.is_some_and(|a| self.view_pos[a] == NONE) {
            self.anchor = None;
        }
        self.view_dirty = false;
        self.last_rebuild = Some(Instant::now());
    }

    // ---- search results ---------------------------------------------------

    /// Shows `entries` in place of the folder listing, keeping the selection and cursor on items
    /// that are still found. Navigating or [`Pane::end_results`] returns to the listing.
    pub fn show_results(&mut self, entries: Vec<Entry>, elapsed: Duration) {
        let mut paths = HashSet::with_capacity(entries.len());
        if self.results
            && self.filter.is_empty()
            && !self.view_dirty
            && self.group_by == GroupBy::None
            && entries.iter().all(|e| paths.insert(e.path.as_os_str()))
        {
            self.replace_results(entries);
            self.staged = None;
            self.state = LoadState::Ready {
                elapsed,
                skipped: 0,
            };
            return;
        }
        let selected: HashSet<PathBuf> = self.selected_entries().map(|e| e.path.clone()).collect();
        let cursor = self.cursor.map(|i| self.entries[i].path.clone());
        if !self.results {
            self.lister.cancel();
            self.request = 0;
        }
        self.clear_entries();
        for e in entries {
            if cursor.as_ref() == Some(&e.path) {
                self.cursor = Some(self.entries.len());
                self.anchor = self.cursor;
            }
            self.selected.push(selected.contains(&e.path));
            self.entries.push(e);
        }
        self.results = true;
        self.filter.clear();
        self.staged = None;
        self.state = LoadState::Ready {
            elapsed,
            skipped: 0,
        };
        self.rebuild_view();
    }

    /// Adds `entries` to the results on show (a search still finding more), keeping the
    /// selection and cursor. Does nothing once the results have ended.
    pub fn append_results(&mut self, entries: Vec<Entry>, elapsed: Duration) {
        if !self.results {
            return;
        }
        let start = self.entries.len();
        for e in entries {
            self.selected.push(false);
            self.entries.push(e);
        }
        self.state = LoadState::Ready {
            elapsed,
            skipped: 0,
        };
        if self.group_by != GroupBy::None || self.view_dirty {
            self.rebuild_view();
        } else {
            self.merge_into_view(start);
        }
    }

    /// Places `entries[start..]` into the sorted, ungrouped view: sorts only those rows and
    /// binary-searches each one's place, so long result lists update cheaply.
    fn merge_into_view(&mut self, start: usize) {
        let (entries, o, spec) = (&self.entries, self.options, self.sort);
        let filter = self.filter.to_lowercase();
        let cmp = |a: usize, b: usize| compare_with(&entries[a], &entries[b], spec, o.sort);
        let mut added: Vec<usize> = (start..entries.len())
            .filter(|&i| shown(&entries[i], o, &filter))
            .collect();
        added.sort_unstable_by(|&a, &b| cmp(a, b));
        let old = std::mem::take(&mut self.view);
        let mut view = Vec::with_capacity(old.len() + added.len());
        let mut from = 0;
        for y in added {
            let at = from + old[from..].partition_point(|&x| !cmp(y, x).is_lt());
            view.extend_from_slice(&old[from..at]);
            view.push(y);
            from = at;
        }
        view.extend_from_slice(&old[from..]);
        self.view_pos = vec![NONE; entries.len()];
        for (pos, &i) in view.iter().enumerate() {
            self.view_pos[i] = pos;
        }
        self.view = view;
        // Rows that are not shown must not stay selected, as in `rebuild_view`.
        for i in start..self.entries.len() {
            if self.view_pos[i] == NONE {
                self.selected[i] = false;
            }
        }
        if self.cursor.is_some_and(|c| self.view_pos[c] == NONE) {
            self.cursor = None;
        }
        if self.anchor.is_some_and(|a| self.view_pos[a] == NONE) {
            self.anchor = None;
        }
        self.last_rebuild = Some(Instant::now());
    }

    /// Replaces the results on show with `fresh` (one entry per path), keeping unchanged rows
    /// where they are and merging in only what changed, instead of re-sorting every row.
    fn replace_results(&mut self, fresh: Vec<Entry>) {
        let entries = std::mem::take(&mut self.entries);
        let selected = std::mem::take(&mut self.selected);
        let view = std::mem::take(&mut self.view);
        let (cursor, anchor) = (self.cursor.take(), self.anchor.take());
        // Keyed by the raw path text: hashing a `Path` walks its components and is much slower.
        let shown: HashMap<&OsStr, usize> = view
            .iter()
            .map(|&i| (entries[i].path.as_os_str(), i))
            .collect();
        let mut kept: Vec<Option<Entry>> = std::iter::repeat_with(|| None)
            .take(entries.len())
            .collect();
        let mut added = Vec::new(); // (entry, selected, had the cursor)
        for e in fresh {
            match shown.get(e.path.as_os_str()) {
                Some(&i) if entries[i] == e => kept[i] = Some(e),
                Some(&i) => added.push((e, selected[i], cursor == Some(i))),
                None => added.push((e, false, false)),
            }
        }
        drop(shown);
        for &i in &view {
            if let Some(e) = kept[i].take() {
                let at = self.entries.len();
                self.view.push(at);
                self.selected.push(selected[i]);
                if cursor == Some(i) {
                    self.cursor = Some(at);
                }
                if anchor == Some(i) {
                    self.anchor = Some(at);
                }
                self.entries.push(e);
            }
        }
        let start = self.entries.len();
        for (e, chosen, had_cursor) in added {
            if had_cursor {
                self.cursor = Some(self.entries.len());
                self.anchor = self.cursor;
            }
            self.selected.push(chosen);
            self.entries.push(e);
        }
        self.merge_into_view(start);
    }

    /// Leaves search results and lists the folder again.
    pub fn end_results(&mut self) {
        if self.results {
            self.results = false;
            self.refresh();
        }
    }

    pub fn is_results(&self) -> bool {
        self.results
    }

    /// Every entry, in listing order, ignoring the type filter (to rebuild a results page).
    pub fn all_entries(&self) -> &[Entry] {
        &self.entries
    }

    // ---- view settings ----------------------------------------------------
    pub fn sort(&self) -> SortSpec {
        self.sort
    }

    pub fn set_sort(&mut self, sort: SortSpec) {
        self.sort = sort;
        self.rebuild_view();
        self.scroll_request = self.cursor.is_some();
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn set_filter(&mut self, filter: String) {
        if filter != self.filter {
            self.filter = filter;
            self.rebuild_view();
        }
    }

    pub fn show_hidden(&self) -> bool {
        self.options.show_hidden
    }

    pub fn set_show_hidden(&mut self, show: bool) {
        self.set_options(ViewOptions {
            show_hidden: show,
            ..self.options
        });
    }

    pub fn options(&self) -> ViewOptions {
        self.options
    }

    pub fn set_options(&mut self, options: ViewOptions) {
        if options != self.options {
            self.options = options;
            self.rebuild_view();
        }
    }

    pub fn group_by(&self) -> GroupBy {
        self.group_by
    }

    pub fn set_group_by(&mut self, by: GroupBy) {
        if by != self.group_by {
            self.group_by = by;
            self.rebuild_view();
            self.scroll_request = self.cursor.is_some();
        }
    }

    /// Group headers in view order; empty when not grouping.
    pub fn groups(&self) -> &[GroupRun] {
        &self.groups
    }

    // ---- view access ------------------------------------------------------

    pub fn len(&self) -> usize {
        self.view.len()
    }

    pub fn is_empty(&self) -> bool {
        self.view.is_empty()
    }

    /// All loaded items, including hidden and filtered-out ones.
    pub fn total(&self) -> usize {
        self.entries.len()
    }

    pub fn entry(&self, pos: usize) -> &Entry {
        &self.entries[self.view[pos]]
    }

    pub fn is_selected(&self, pos: usize) -> bool {
        self.selected[self.view[pos]]
    }

    pub fn cursor_pos(&self) -> Option<usize> {
        // `view_pos` lags new entries until the throttled rebuild, so a fresh cursor may be past it.
        self.cursor
            .and_then(|i| self.view_pos.get(i).copied())
            .filter(|&p| p != NONE)
    }

    pub fn cursor_entry(&self) -> Option<&Entry> {
        self.cursor_pos().map(|p| self.entry(p))
    }

    /// Selected items in view order.
    pub fn selected_entries(&self) -> impl Iterator<Item = &Entry> {
        self.view
            .iter()
            .filter(|&&i| self.selected[i])
            .map(|&i| &self.entries[i])
    }

    /// (number selected, total bytes of selected files)
    pub fn selection_summary(&self) -> (usize, u64) {
        self.selected_entries()
            .fold((0, 0), |(n, b), e| (n + 1, b + e.size.unwrap_or(0)))
    }

    /// Returns the cursor position once after it moved programmatically, so the UI can scroll to it.
    pub fn take_scroll_request(&mut self) -> Option<usize> {
        std::mem::take(&mut self.scroll_request)
            .then(|| self.cursor_pos())
            .flatten()
    }

    // ---- selection --------------------------------------------------------

    pub fn click(&mut self, pos: usize, ctrl: bool, shift: bool) {
        if pos >= self.view.len() {
            return;
        }
        let idx = self.view[pos];
        if shift {
            let anchor_pos = self
                .anchor
                .and_then(|a| self.view_pos.get(a).copied())
                .filter(|&p| p != NONE)
                .unwrap_or(pos);
            if !ctrl {
                self.selected.fill(false);
            }
            let (lo, hi) = (anchor_pos.min(pos), anchor_pos.max(pos));
            for p in lo..=hi {
                self.selected[self.view[p]] = true;
            }
            if self.anchor.is_none() {
                self.anchor = Some(idx);
            }
        } else if ctrl {
            self.selected[idx] = !self.selected[idx];
            self.anchor = Some(idx);
        } else {
            self.selected.fill(false);
            self.selected[idx] = true;
            self.anchor = Some(idx);
        }
        self.cursor = Some(idx);
    }

    /// Selects `pos` alone unless it's already part of the selection (right-click behaviour).
    pub fn ensure_selected(&mut self, pos: usize) {
        if pos < self.view.len() && !self.is_selected(pos) {
            self.click(pos, false, false);
        }
    }

    /// Keyboard movement. `ctrl` moves the cursor without changing the selection.
    pub fn move_cursor(&mut self, delta: isize, shift: bool, ctrl: bool) {
        if self.view.is_empty() {
            return;
        }
        let last = self.view.len() as isize - 1;
        let target = match self.cursor_pos() {
            None if delta >= 0 => 0,
            None => last,
            Some(c) => (c as isize + delta).clamp(0, last),
        };
        self.cursor_to(target as usize, shift, ctrl);
    }

    pub fn cursor_to(&mut self, pos: usize, shift: bool, ctrl: bool) {
        if pos >= self.view.len() {
            return;
        }
        if ctrl && !shift {
            self.cursor = Some(self.view[pos]);
        } else {
            self.click(pos, false, shift);
        }
        self.scroll_request = true;
    }

    pub fn toggle_at_cursor(&mut self) {
        if let Some(p) = self.cursor_pos() {
            self.click(p, true, false);
        }
    }

    pub fn select_all(&mut self) {
        for &i in &self.view {
            self.selected[i] = true;
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.fill(false);
    }

    /// Type-to-select: jumps to the next item whose name starts with `prefix` (lowercase).
    pub fn select_by_prefix(&mut self, prefix: &str) -> bool {
        let n = self.view.len();
        if n == 0 || prefix.is_empty() {
            return false;
        }
        // A single key cycles through matches; a longer prefix refines the current match.
        let start = match self.cursor_pos() {
            Some(c) if prefix.chars().count() == 1 => c + 1,
            Some(c) => c,
            None => 0,
        };
        let found = (0..n)
            .map(|k| (start + k) % n)
            .find(|&p| self.entry(p).sort_name.starts_with(prefix));
        if let Some(p) = found {
            self.cursor_to(p, false, false);
        }
        found.is_some()
    }
}

/// Whether `e` passes the hidden/protected options and the type-to-filter text (lowercase).
fn shown(e: &Entry, o: ViewOptions, filter: &str) -> bool {
    let visible = if e.hidden && e.system {
        o.show_protected
    } else {
        o.show_hidden || !e.hidden
    };
    visible && filter::matches(&e.sort_name, filter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn wait(p: &mut Pane) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while p.is_listing() {
            assert!(Instant::now() < deadline, "timed out");
            p.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn names(p: &Pane) -> Vec<String> {
        (0..p.len())
            .map(|i| p.entry(i).display_name.clone())
            .collect()
    }

    fn sel(p: &Pane) -> Vec<String> {
        p.selected_entries()
            .map(|e| e.display_name.clone())
            .collect()
    }

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture(tag: &str) -> TempDir {
        let d = std::env::temp_dir().join(format!("mp-pane-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("dir").join("child")).unwrap();
        for n in ["a1.txt", "a2.txt", "a10.txt", "b.rs"] {
            fs::write(d.join(n), n).unwrap();
        }
        TempDir(d)
    }

    #[test]
    fn refresh_keeps_the_shown_list_until_the_new_one_is_complete() {
        let t = fixture("staged");
        let mut p = Pane::new(|| {});
        p.navigate(t.0.clone());
        wait(&mut p);
        p.click(1, false, false);
        fs::write(t.0.join("c.md"), "x").unwrap();
        p.refresh();
        // Mid-refresh the old list, selection and Ready state stay as they were.
        assert!(p.is_listing());
        assert!(matches!(p.state(), LoadState::Ready { .. }));
        assert_eq!(p.len(), 5);
        assert_eq!(sel(&p), ["a1.txt"]);
        wait(&mut p);
        assert_eq!(p.len(), 6);
        assert_eq!(sel(&p), ["a1.txt"]);
        assert_eq!(
            p.take_scroll_request(),
            None,
            "a quiet refresh never scrolls"
        );
    }

    #[test]
    fn cursor_on_an_entry_newer_than_the_view_is_not_a_crash() {
        let t = fixture("lag");
        let mut p = Pane::new(|| {});
        p.navigate_selecting(t.0.clone(), t.0.join("b.rs"));
        // Apply batches without the view rebuild, as a throttled frame does.
        let deadline = Instant::now() + Duration::from_secs(10);
        while p.entries.len() < 5 {
            assert!(Instant::now() < deadline, "timed out");
            if let Some(ev) = p.lister.try_recv()
                && ev.id() == p.request
            {
                p.apply(ev);
            }
        }
        assert!(p.cursor.is_some() && p.view_pos.len() < p.entries.len());
        assert_eq!(p.cursor_pos(), None);
        p.click(0, false, true);
    }

    #[test]
    fn navigation_selection_and_refresh() {
        let t = fixture("nav");
        let mut p = Pane::new(|| {});
        p.navigate(t.0.clone());
        wait(&mut p);
        assert_eq!(names(&p), ["dir", "a1.txt", "a2.txt", "a10.txt", "b.rs"]);

        // After an operation the new items are selected, even if another refresh overlaps.
        fs::write(t.0.join("new.txt"), "x").unwrap();
        p.refresh_selecting(&[t.0.join("new.txt")]);
        p.refresh();
        wait(&mut p);
        assert_eq!(sel(&p), ["new.txt"]);
        assert_eq!(p.cursor_pos(), p.find(&t.0.join("new.txt")));
        fs::remove_file(t.0.join("new.txt")).unwrap();
        p.refresh();
        wait(&mut p);
        p.clear_selection();

        p.click(1, false, false);
        p.click(3, false, true);
        assert_eq!(sel(&p), ["a1.txt", "a2.txt", "a10.txt"]);
        p.click(2, true, false);
        assert_eq!(sel(&p), ["a1.txt", "a10.txt"]);

        // Filtering hides and deselects non-matching items.
        p.set_filter("*.txt".into());
        assert_eq!(p.len(), 3);
        p.set_filter("b".into());
        assert_eq!(sel(&p), Vec::<String>::new());
        p.set_filter(String::new());

        // Refresh keeps selection and picks up new files.
        p.click(4, false, false);
        fs::write(t.0.join("c.md"), "x").unwrap();
        p.refresh();
        wait(&mut p);
        assert_eq!(p.len(), 6);
        assert_eq!(sel(&p), ["b.rs"]);

        // Into a child and back up re-selects the folder we came from.
        p.navigate(t.0.join("dir"));
        wait(&mut p);
        assert_eq!(names(&p), ["child"]);
        p.up();
        wait(&mut p);
        assert_eq!(p.cursor_entry().unwrap().display_name, "dir");
        p.back(1);
        wait(&mut p);
        assert_eq!(p.current(), Some(t.0.join("dir").as_path()));
    }

    #[test]
    fn keyboard_and_type_ahead() {
        let t = fixture("keys");
        let mut p = Pane::new(|| {});
        p.navigate(t.0.clone());
        wait(&mut p);
        p.move_cursor(1, false, false);
        assert_eq!(p.cursor_pos(), Some(0));
        p.move_cursor(2, true, false);
        assert_eq!(sel(&p), ["dir", "a1.txt", "a2.txt"]);
        p.move_cursor(100, false, true);
        assert_eq!(p.cursor_pos(), Some(4));
        assert_eq!(p.selection_summary().0, 3);
        assert!(p.select_by_prefix("a"));
        assert_eq!(p.cursor_entry().unwrap().display_name, "a1.txt");
        assert!(p.select_by_prefix("a"));
        assert_eq!(p.cursor_entry().unwrap().display_name, "a2.txt");
        assert!(p.select_by_prefix("a1"));
        assert_eq!(p.cursor_entry().unwrap().display_name, "a10.txt");
        assert!(!p.select_by_prefix("zz"));
        p.select_all();
        assert_eq!(p.selection_summary().0, 5);
    }

    #[test]
    fn search_results_survive_refresh_until_ended() {
        let t = fixture("results");
        let mut p = Pane::new(|| {});
        p.navigate(t.0.clone());
        wait(&mut p);
        let hit = p.entries[1].clone();
        p.show_results(vec![hit.clone()], Duration::ZERO);
        assert!(p.is_results());
        p.refresh();
        assert_eq!(names(&p), [hit.display_name.as_str()]);
        p.end_results();
        wait(&mut p);
        assert!(!p.is_results());
        assert_eq!(names(&p), ["dir", "a1.txt", "a2.txt", "a10.txt", "b.rs"]);
    }

    #[test]
    fn appended_results_keep_the_selection_and_stop_once_ended() {
        let t = fixture("append");
        let mut p = Pane::new(|| {});
        p.navigate(t.0.clone());
        wait(&mut p);
        let named = |name: &str| {
            p.entries
                .iter()
                .find(|e| e.display_name == name)
                .unwrap()
                .clone()
        };
        let (b, a1, dir) = (named("b.rs"), named("a1.txt"), named("dir"));
        p.show_results(vec![b.clone()], Duration::ZERO);
        p.select_all();
        p.append_results(vec![a1.clone()], Duration::from_millis(5));
        assert_eq!(names(&p), ["a1.txt", "b.rs"]);
        assert_eq!(sel(&p), ["b.rs"]);
        p.end_results();
        p.append_results(vec![dir], Duration::ZERO);
        wait(&mut p);
        assert!(!p.is_results());
        assert_eq!(names(&p), ["dir", "a1.txt", "a2.txt", "a10.txt", "b.rs"]);
    }

    #[test]
    fn appended_batches_sort_like_one_full_result_set() {
        let t = fixture("merge");
        let mut p = Pane::new(|| {});
        p.navigate(t.0.clone());
        wait(&mut p);
        let pick = |name: &str| {
            p.entries
                .iter()
                .find(|e| e.display_name == name)
                .unwrap()
                .clone()
        };
        let (file, dir) = (pick("b.rs"), pick("dir"));
        assert!(dir.is_dir && !file.is_dir);
        let make = |i: usize| {
            let mut e = if i % 7 == 0 {
                dir.clone()
            } else {
                file.clone()
            };
            let name = format!("n{}", (i * 37) % 101);
            e.name = name.clone().into();
            e.display_name = name.clone();
            e.sort_name = name.clone();
            e.path = t.0.join(&name);
            e.hidden = i % 11 == 0;
            e
        };
        let all: Vec<Entry> = (0..101).map(make).collect();
        let mut whole = Pane::new(|| {});
        whole.navigate(t.0.clone());
        wait(&mut whole);
        whole.show_results(all.clone(), Duration::ZERO);
        p.show_results(all[..10].to_vec(), Duration::ZERO);
        p.click(0, false, false);
        for batch in all[10..].chunks(13) {
            p.append_results(batch.to_vec(), Duration::ZERO);
        }
        assert_eq!(names(&p), names(&whole));
        assert_eq!(p.len(), 101 - 10, "hidden entries stay out of the view");
        assert_eq!(sel(&p).len(), 1, "the selection survives appends");
        for pos in 0..p.len() {
            assert_eq!(p.view_pos[p.view[pos]], pos);
        }
    }

    #[test]
    fn replaced_results_match_a_full_rebuild_and_keep_the_selection() {
        let t = fixture("replace");
        let mut p = Pane::new(|| {});
        p.navigate(t.0.clone());
        wait(&mut p);
        let file = p.entries.iter().find(|e| !e.is_dir).unwrap().clone();
        let make = |n: usize, size: u64, hidden: bool| {
            let mut e = file.clone();
            let name = format!("r{n:03}");
            e.name = name.clone().into();
            e.display_name = name.clone();
            e.sort_name = name.clone();
            e.path = t.0.join(&name);
            e.size = Some(size);
            e.hidden = hidden;
            e
        };
        p.set_sort(SortSpec {
            key: SortKey::Size,
            ascending: true,
        });
        let before: Vec<Entry> = (0..60)
            .map(|n| make(n, (n * 7 % 13) as u64, n % 9 == 0))
            .collect();
        p.show_results(before, Duration::ZERO);
        let at = |p: &Pane, name: &str| names(p).iter().position(|n| n == name).unwrap();
        p.click(at(&p, "r010"), false, false); // kept unchanged
        p.click(at(&p, "r020"), true, false); // changes size, so moves
        p.click(at(&p, "r030"), true, false); // removed
        p.click(at(&p, "r040"), true, false); // becomes hidden
        p.cursor_to(at(&p, "r020"), false, true);
        let after: Vec<Entry> = (0..75)
            .filter(|&n| n != 30)
            .map(|n| match n {
                20 => make(n, 99, false),
                40 => make(n, (n * 7 % 13) as u64, true),
                _ => make(n, (n * 7 % 13) as u64, n % 9 == 0),
            })
            .collect();
        p.show_results(after.clone(), Duration::from_millis(3));
        let mut whole = Pane::new(|| {});
        whole.set_sort(p.sort);
        whole.navigate(t.0.clone());
        wait(&mut whole);
        whole.show_results(after, Duration::ZERO);
        assert_eq!(names(&p), names(&whole));
        assert_eq!(sel(&p), ["r010", "r020"]);
        assert_eq!(p.cursor_entry().unwrap().display_name, "r020");
        assert_eq!(names(&p).last().unwrap(), "r020", "the changed row moved");
        for pos in 0..p.len() {
            assert_eq!(p.view_pos[p.view[pos]], pos);
        }
    }

    #[test]
    fn folder_sizes_fill_in_and_resort() {
        let t = fixture("dirsize");
        fs::create_dir_all(t.0.join("zz")).unwrap();
        let mut p = Pane::new(|| {});
        p.set_sort(SortSpec {
            key: SortKey::Size,
            ascending: false,
        });
        p.navigate(t.0.clone());
        wait(&mut p);
        let dirs = |p: &Pane| names(p).into_iter().take(2).collect::<Vec<_>>();
        let zz = t.0.join("zz");
        assert!(p.set_dir_sizes(|d| Some(if d == zz { 500 } else { 1 })));
        p.update_view();
        assert_eq!(dirs(&p), ["zz", "dir"]);
        assert!(!p.set_dir_sizes(|d| Some(if d == zz { 500 } else { 1 })));
        p.forget_dir_sizes(|d| d == zz);
        assert_eq!(
            (0..p.len())
                .map(|i| p.entry(i))
                .find(|e| e.path == zz)
                .unwrap()
                .size,
            None
        );
    }

    #[test]
    fn failed_listing_reports_error() {
        let mut p = Pane::new(|| {});
        p.navigate(std::env::temp_dir().join("mp-definitely-missing-folder"));
        wait(&mut p);
        assert!(
            matches!(p.state(), LoadState::Failed(e) if e.kind == crate::error::FsErrorKind::NotFound)
        );
        assert!(p.is_empty());
    }

    #[test]
    fn grouping_orders_groups_and_reports_runs() {
        let t = fixture("group");
        let mut p = Pane::new(|| {});
        p.navigate(t.0.clone());
        wait(&mut p);
        p.set_group_by(GroupBy::Type);
        assert_eq!(names(&p), ["dir", "b.rs", "a1.txt", "a2.txt", "a10.txt"]);
        let labels: Vec<_> = p
            .groups()
            .iter()
            .map(|g| (g.start, g.len, g.label.as_str()))
            .collect();
        assert_eq!(
            labels,
            [(0, 1, "Folders"), (1, 1, "RS File"), (2, 3, "TXT File")]
        );
        p.set_group_by(GroupBy::None);
        assert!(p.groups().is_empty());
        assert_eq!(names(&p), ["dir", "a1.txt", "a2.txt", "a10.txt", "b.rs"]);
    }
}
