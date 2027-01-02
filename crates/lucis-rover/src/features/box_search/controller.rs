//! The toolbar search box: as you type, finds matches in the current folder and every folder
//! below it and shows them in the file list. Uses the file-name index (Everything-style, results
//! in milliseconds and kept live) when the folder is indexed; otherwise walks the folder with the
//! same query language, showing results as they're found.

use std::{
    path::Path,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

use lucis_rover_index::{
    query::Query,
    store::{SortBy, Visibility},
};

use crate::{app::App, ui::repaint::wake};

use super::state::*;

impl App {
    /// Polls every tab's owned request and drives active-tab searches once per frame.
    pub(crate) fn drive_box_search(&mut self) {
        for side in &mut self.navigation.sides {
            for tab in side.tabs.iter_mut() {
                let b = &mut tab.search;
                // Opening a folder from the results leaves the search.
                if b.sent
                    .as_ref()
                    .is_some_and(|key| tab.pane.current() != Some(key.folder.as_path()))
                {
                    b.clear();
                    continue;
                }
                // A refresh that found the same results leaves the list as it is.
                if let Some(found) = b.poll()
                    && !(tab.pane.is_results() && tab.pane.all_entries() == found.entries)
                {
                    tab.pane.show_results(found.entries, found.elapsed);
                }
            }
        }
        let (epoch, changes) = self.services.index.shared().map_or((0, 0), |s| {
            (
                s.epoch.load(Ordering::Relaxed),
                s.changes.load(Ordering::Relaxed),
            )
        });
        let content_changes = self
            .services
            .content
            .shared()
            .map_or((0, 0), |c| c.revision());
        let (hidden, protected) = (
            self.preferences.settings.show_hidden,
            self.preferences.settings.show_protected,
        );
        let mut notices = Vec::new();
        for s in 0..2 {
            let tab = self.navigation.sides[s].tabs.active_mut();
            let folder = tab.pane.current().map(Path::to_path_buf);
            let b = &mut tab.search;
            if b.hold_files(&mut tab.pane) {
                continue;
            }
            let text = b.text.trim();
            let Some(folder) = folder.filter(|f| !text.is_empty() && f.is_absolute()) else {
                if b.sent.is_some() || tab.pane.is_results() {
                    b.clear();
                    tab.pane.end_results();
                }
                continue;
            };
            let key = Key {
                text: text.to_owned(),
                folder,
                hidden,
                protected,
                epoch,
                changes,
                tags: self.features.tags.rev,
                content: content_changes,
            };
            if b.sent.as_ref() == Some(&key) {
                continue;
            }
            let typed = b
                .sent
                .as_ref()
                .is_none_or(|k| k.text != key.text || k.folder != key.folder);
            if typed && b.edited.is_some_and(|t| t.elapsed() < DEBOUNCE) {
                self.ctx.request_repaint_after(DEBOUNCE);
                continue;
            }
            let refresh = match b.should_refresh(
                &key,
                self.services.index.shared().map(AsRef::as_ref),
                self.services.content.shared().map(AsRef::as_ref),
            ) {
                Ok(refresh) => refresh,
                Err(error) => {
                    notices.push(format!(
                        "Search change tracking: {error}; rechecking the folder directly."
                    ));
                    !b.defer_version_change(&key)
                }
            };
            let patched = match self.services.index.shared() {
                Some(names) if refresh => b.patch(
                    &key,
                    names,
                    &mut tab.pane,
                    self.preferences.settings.box_search_limit,
                ),
                _ => Ok(Some(false)),
            };
            let retry = match patched {
                Ok(Some(true)) => continue,
                Ok(Some(false)) => false,
                Ok(None) => true,
                Err(error) => {
                    notices.push(format!(
                        "Search change tracking: {error}; searching the folder again."
                    ));
                    false
                }
            };
            if !refresh || retry {
                if !b.busy && b.sent.as_ref() != Some(&key) {
                    self.ctx.request_repaint_after(Duration::from_millis(50));
                }
                continue;
            }
            b.stop();
            b.quiet = !typed;
            b.sent = Some(key.clone());
            let wake = wake(&self.ctx);
            let (tag_terms, rest) = crate::tags::split_query(&key.text);
            if !tag_terms.is_empty() {
                b.content_terms.clear();
                let rest = rest.trim();
                let query = if rest.is_empty() {
                    None
                } else {
                    match Query::parse(rest) {
                        Ok(q) => Some(q),
                        Err(e) => {
                            b.busy = false;
                            b.status = Some(Status {
                                count: 0,
                                total: 0,
                                elapsed: Duration::ZERO,
                                indexed: false,
                                error: Some(e),
                                note: None,
                            });
                            continue;
                        }
                    }
                };
                let paths = self.features.tags.matching(&tag_terms);
                let vis = Visibility { hidden, protected };
                let limit = self.preferences.settings.box_search_limit;
                b.start("tag-search", &wake, move |cancel, report| {
                    let start = Instant::now();
                    report(tagged(&paths, query.as_ref(), vis, limit, cancel, start));
                });
                continue;
            }
            let (content_terms, rest) = crate::content_svc::split_query(&key.text);
            b.content_terms = content_terms.clone();
            if !content_terms.is_empty() {
                let query = if rest.is_empty() {
                    None
                } else {
                    match Query::parse(&rest) {
                        Ok(q) => Some(q),
                        Err(e) => {
                            b.busy = false;
                            b.status = Some(Status {
                                count: 0,
                                total: 0,
                                elapsed: Duration::ZERO,
                                indexed: false,
                                error: Some(e),
                                note: None,
                            });
                            continue;
                        }
                    }
                };
                let job = ContentJob {
                    folder: key.folder.clone(),
                    terms: content_terms,
                    query,
                    vis: Visibility { hidden, protected },
                    limit: self.preferences.settings.box_search_limit,
                    everything: self.preferences.settings.everything_ipc,
                    index: self.services.content.shared().cloned(),
                };
                b.start_content(job, &wake);
                continue;
            }
            let query = match Query::parse(&key.text) {
                Ok(q) => q,
                Err(e) => {
                    b.busy = false;
                    b.status = Some(Status {
                        count: 0,
                        total: 0,
                        elapsed: Duration::ZERO,
                        indexed: false,
                        error: Some(e),
                        note: None,
                    });
                    continue;
                }
            };
            let shared = self.services.index.shared().cloned();
            let vis = Visibility { hidden, protected };
            let limit = self.preferences.settings.box_search_limit;
            b.start_fallible("box-search", &wake, move |cancel, report| {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let start = Instant::now();
                if let Some(shared) = shared {
                    let ix = shared.read()?;
                    if let Some(scope) = ix.lookup(&crate::index_svc::index_path(&key.folder)) {
                        let Some(mut ids) = ix.search(&query, Some(scope), vis, cancel) else {
                            return Ok(());
                        };
                        let total = ids.len();
                        if total > cap(limit) {
                            ix.sort(&mut ids, SortBy::Name, true);
                            ids.truncate(cap(limit));
                        }
                        let mut entries = Vec::with_capacity(ids.len());
                        for &id in &ids {
                            if cancel.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            entries.push(entry_of(&ix, id));
                        }
                        drop(ix);
                        report(Found {
                            entries,
                            total,
                            elapsed: start.elapsed(),
                            indexed: true,
                            note: None,
                            partial: false,
                            global_changes: false,
                        });
                        return Ok(());
                    }
                }
                walk(&key.folder, &query, vis, limit, cancel, start, report);
                Ok(())
            });
        }
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
    }
}
