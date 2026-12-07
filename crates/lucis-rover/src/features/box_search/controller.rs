//! The toolbar search box: as you type, finds matches in the current folder and every folder
//! below it and shows them in the file list. Uses the file-name index (Everything-style, results
//! in milliseconds and kept live) when the folder is indexed; otherwise walks the folder with the
//! same query language, showing results as they're found.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use lucis_rover_index::{
    query::Query,
    store::{SortBy, Visibility},
};

use crate::app::{App, Msg};

use super::state::*;

impl App {
    /// Starts, refreshes or ends the search of each visible tab. Call once per frame.
    pub(crate) fn drive_box_search(&mut self) {
        let (epoch, changes) = self.index.shared().map_or((0, 0), |s| {
            (
                s.epoch.load(Ordering::Relaxed),
                s.changes.load(Ordering::Relaxed),
            )
        });
        let content_changes = self
            .content
            .shared()
            .map_or(0, |c| c.changes.load(Ordering::Relaxed));
        let (hidden, protected) = (self.settings.show_hidden, self.settings.show_protected);
        for s in 0..2 {
            let tab = self.sides[s].tabs.active_mut();
            let id = tab.id;
            let folder = tab.pane.current().map(Path::to_path_buf);
            let b = &mut tab.search;
            // Opening a folder from the results leaves the search.
            if b.sent
                .as_ref()
                .is_some_and(|k| Some(&k.folder) != folder.as_ref())
            {
                b.clear();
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
                tags: self.tags.rev,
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
            // Index changes only matter to results that came from the index.
            if !typed
                && b.sent.as_ref().is_some_and(|k| {
                    k.hidden == key.hidden
                        && k.protected == key.protected
                        && k.tags == key.tags
                        && k.content == key.content
                })
                && b.status.as_ref().is_some_and(|st| !st.indexed)
            {
                b.sent = Some(key);
                continue;
            }
            b.stop();
            b.sent = Some(key.clone());
            b.generation += 1;
            b.busy = true;
            let cancel = Arc::new(AtomicBool::new(false));
            b.cancel = Some(cancel.clone());
            let (tag_terms, rest) = crate::tags::split_query(&key.text);
            if !tag_terms.is_empty() {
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
                            });
                            continue;
                        }
                    }
                };
                let paths = self.tags.matching(&tag_terms);
                let generation = b.generation;
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                let vis = Visibility { hidden, protected };
                thread::Builder::new()
                    .name("tag-search".into())
                    .spawn(move || {
                        let start = Instant::now();
                        let found = tagged(&paths, query.as_ref(), vis, &cancel, start);
                        if !cancel.load(Ordering::Relaxed)
                            && tx
                                .send(Msg::BoxSearch(id, generation, Box::new(Ok(found))))
                                .is_ok()
                        {
                            ctx.request_repaint();
                        }
                    })
                    .ok();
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
                            });
                            continue;
                        }
                    }
                };
                let generation = b.generation;
                let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                let job = ContentJob {
                    folder: key.folder.clone(),
                    terms: content_terms,
                    query,
                    vis: Visibility { hidden, protected },
                    everything: self.settings.everything_ipc,
                    index: self.content.shared().cloned(),
                };
                thread::Builder::new()
                    .name("content-search".into())
                    .spawn(move || {
                        job.run(&cancel, |found| {
                            if !cancel.load(Ordering::Relaxed)
                                && tx
                                    .send(Msg::BoxSearch(id, generation, Box::new(Ok(found))))
                                    .is_ok()
                            {
                                ctx.request_repaint();
                            }
                        });
                    })
                    .ok();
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
                    });
                    continue;
                }
            };
            let generation = b.generation;
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            let shared = self.index.shared().cloned();
            let vis = Visibility { hidden, protected };
            thread::Builder::new()
                .name("box-search".into())
                .spawn(move || {
                    let send = |r: Result<Found, String>| {
                        if !cancel.load(Ordering::Relaxed)
                            && tx.send(Msg::BoxSearch(id, generation, Box::new(r))).is_ok()
                        {
                            ctx.request_repaint();
                        }
                    };
                    let start = Instant::now();
                    if let Some(shared) = shared {
                        let ix = shared.read();
                        if let Some(scope) = ix.lookup(&crate::index_svc::index_path(&key.folder)) {
                            let Some(mut ids) = ix.search(&query, Some(scope), vis, &cancel) else {
                                return;
                            };
                            let total = ids.len();
                            if total > MAX_RESULTS {
                                ix.sort(&mut ids, SortBy::Name, true);
                                ids.truncate(MAX_RESULTS);
                            }
                            let entries = ids.iter().map(|&i| entry_of(&ix, i)).collect();
                            drop(ix);
                            return send(Ok(Found {
                                entries,
                                total,
                                elapsed: start.elapsed(),
                                indexed: true,
                                partial: false,
                            }));
                        }
                    }
                    walk(&key.folder, &query, vis, &cancel, start, |found| {
                        send(Ok(found))
                    });
                })
                .ok();
        }
    }

    pub(crate) fn box_search_done(
        &mut self,
        tab_id: u64,
        generation: u64,
        r: Result<Found, String>,
    ) {
        for side in &mut self.sides {
            let Some(tab) = side.tabs.iter_mut().find(|t| t.id == tab_id) else {
                continue;
            };
            let b = &mut tab.search;
            if b.generation != generation || b.sent.is_none() {
                return;
            }
            match r {
                Ok(found) => {
                    b.busy = found.partial;
                    b.status = Some(Status {
                        count: found.entries.len(),
                        total: found.total,
                        elapsed: found.elapsed,
                        indexed: found.indexed,
                        error: None,
                    });
                    tab.pane.show_results(found.entries, found.elapsed);
                }
                Err(e) => {
                    b.busy = false;
                    b.status = Some(Status {
                        count: 0,
                        total: 0,
                        elapsed: Duration::ZERO,
                        indexed: false,
                        error: Some(e),
                    });
                }
            }
            return;
        }
    }
}
