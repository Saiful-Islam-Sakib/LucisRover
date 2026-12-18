//! Quick-look loading and result ownership, independent of texture and text layout caches.

use std::path::PathBuf;

use super::{markdown::state::Session, table::state::Session as TableSession};
use crate::services::{
    highlight,
    plugins::Snapshot,
    preview::{
        self, PreviewContent, PreviewData,
        markdown::Markdown,
        table::{PAGE_SIZES, Page, Table},
    },
    tasks::{self, CancelToken, Task},
    wake::Wake,
};
use lucis_rover_ops::osfs;

#[derive(Default)]
pub(super) struct PreviewModel {
    pub(super) open: bool,
    task: Option<Task<Result<Loaded, String>>>,
    pub(super) loading: bool,
    pub(super) data: Option<PreviewData>,
    pub(super) error: Option<String>,
    pub(super) markdown: Option<Session>,
    pub(super) table: Option<TableSession>,
    /// Rows per table page; kept for the app session so each table opens the same way.
    table_rows: Option<usize>,
    requested: Option<Requested>,
}

struct Loaded {
    data: PreviewData,
    markdown: Option<Result<Markdown, String>>,
    table: Option<Result<(Table, Page), String>>,
}

struct Requested {
    path: PathBuf,
    plugins: Snapshot,
    wake: Wake,
}

impl PreviewModel {
    fn start(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<Loaded, String> + Send + 'static,
    ) {
        self.remember_rows();
        self.task = None;
        self.open = true;
        self.loading = true;
        self.data = None;
        self.error = None;
        self.markdown = None;
        self.table = None;
        self.requested = None;
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        match tasks::spawn("preview", wake, cancel, move || work(&worker_cancel)) {
            Ok(task) => self.task = Some(task),
            Err(error) => {
                self.loading = false;
                self.error = Some(error.to_string());
            }
        }
    }

    pub(super) fn request(&mut self, path: PathBuf, dark: bool, plugins: Snapshot, wake: &Wake) {
        let requested = Requested {
            path: path.clone(),
            plugins: plugins.clone(),
            wake: wake.clone(),
        };
        let rows = self.rows();
        self.start(wake, move |cancel| {
            if cancel.is_cancelled() {
                return Err("Preview cancelled.".into());
            }
            let mut data = preview::load(path, &plugins)?;
            if cancel.is_cancelled() {
                return Err("Preview cancelled.".into());
            }
            let table = table_page(&data, rows, cancel);
            let markdown = match &data.content {
                PreviewContent::Text(text) if preview::markdown::supports(&data.path) => {
                    Some(Markdown::parse(text))
                }
                _ => None,
            };
            if let PreviewContent::Text(text) = &mut data.content
                && !matches!(table, Some(Ok(_)))
                && let Some(spans) = highlight::spans(&data.path, text, dark)
            {
                data.content = PreviewContent::Code(std::mem::take(text), spans);
            }
            Ok(Loaded {
                data,
                markdown,
                table,
            })
        });
        self.requested = Some(requested);
    }

    pub(super) fn refresh_plugins(&mut self, plugins: &Snapshot, dark: bool, wake: &Wake) -> bool {
        if !self.open {
            return false;
        }
        let Some(requested) = &self.requested else {
            return false;
        };
        if requested.plugins.same_revision(plugins) {
            return false;
        }
        let path = requested.path.clone();
        self.request(path, dark, plugins.clone(), wake);
        true
    }

    pub(super) fn poll(&mut self) -> Option<u64> {
        let task = self.task.as_mut()?;
        let id = task.generation();
        let result = task.try_take()?;
        self.task = None;
        self.loading = false;
        match result {
            Ok(Ok(Loaded {
                data,
                markdown,
                table,
            })) => {
                self.error = None;
                self.data = Some(data);
                self.markdown = markdown.map(Session::new);
                match table {
                    Some(Ok((table, page))) => {
                        let wake = self.requested.as_ref().map(|r| r.wake.clone());
                        let wake = wake.unwrap_or_else(|| Wake::new(|_| {}));
                        self.table = Some(TableSession::new(table, page, self.rows(), &wake));
                    }
                    Some(Err(error)) => self.error = Some(error),
                    None => {}
                }
            }
            Ok(Err(error)) => {
                self.data = None;
                self.error = Some(error);
            }
            Err(error) => {
                self.data = None;
                self.error = Some(error.to_string());
            }
        }
        Some(id)
    }

    pub(super) fn close(&mut self) {
        self.remember_rows();
        self.task = None;
        self.open = false;
        self.loading = false;
        self.data = None;
        self.error = None;
        self.markdown = None;
        self.table = None;
        self.requested = None;
    }

    pub(super) fn rows(&self) -> usize {
        self.table_rows.unwrap_or(PAGE_SIZES[0])
    }

    pub(super) fn remember_rows(&mut self) {
        if let Some(table) = &self.table {
            self.table_rows = Some(table.size);
        }
    }
}

/// Opens CSV/TSV files as a paged table unless a plugin or folder preview owns them.
fn table_page(
    data: &PreviewData,
    rows: usize,
    cancel: &CancelToken,
) -> Option<Result<(Table, Page), String>> {
    if !preview::table::supports(&data.path)
        || matches!(
            data.content,
            PreviewContent::Plugin(..) | PreviewContent::Folder(_)
        )
        || !osfs::symlink_metadata(&data.path).is_ok_and(|m| m.file_type().is_file())
    {
        return None;
    }
    Some(Table::open(&data.path).and_then(|table| {
        let page = table.page((0, table.start), 0, rows, cancel)?;
        Ok((table, page))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::mpsc::{self, Receiver, Sender},
        time::{Duration, Instant},
    };

    fn data(name: &str) -> Loaded {
        let data = PreviewData {
            path: PathBuf::from(name),
            size: None,
            modified: None,
            content: PreviewContent::Info(name.into()),
            props: Vec::new(),
        };
        Loaded {
            data,
            markdown: None,
            table: None,
        }
    }

    type Controlled = (Sender<Result<Loaded, String>>, CancelToken, Receiver<()>);

    fn controlled(model: &mut PreviewModel) -> Controlled {
        let (result, rx) = mpsc::channel();
        let (token, token_rx) = mpsc::channel();
        let (notified, notification) = mpsc::channel();
        model.start(
            &Wake::new(move |_| {
                let _ = notified.send(());
            }),
            move |cancel| {
                token.send(cancel.clone()).unwrap();
                rx.recv_timeout(Duration::from_secs(3)).unwrap()
            },
        );
        (
            result,
            token_rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            notification,
        )
    }

    fn finish(model: &mut PreviewModel) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while model.loading {
            assert!(Instant::now() < deadline, "preview task timed out");
            model.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn replacing_a_queued_result_cancels_it_and_resets_each_request() {
        let mut model = PreviewModel::default();
        let (old, old_cancel, queued) = controlled(&mut model);
        old.send(Ok(data("old"))).unwrap();
        queued.recv_timeout(Duration::from_secs(3)).unwrap();
        let (current, _, _) = controlled(&mut model);
        assert!(old_cancel.is_cancelled());
        assert!(model.poll().is_none());
        assert!(model.loading && model.data.is_none() && model.open);
        current.send(Ok(data("current"))).unwrap();
        finish(&mut model);
        assert_eq!(model.data.as_ref().unwrap().path, PathBuf::from("current"));

        let (next, _, _) = controlled(&mut model);
        assert!(model.loading && model.data.is_none() && model.error.is_none());
        next.send(Err("current failure".into())).unwrap();
        finish(&mut model);
        assert!(!model.loading && model.data.is_none());
        assert_eq!(model.error.as_deref(), Some("current failure"));

        let (next, _, _) = controlled(&mut model);
        assert!(model.loading && model.error.is_none());
        next.send(Ok(data("recovered"))).unwrap();
        finish(&mut model);
        assert!(model.error.is_none());
        assert_eq!(
            model.data.as_ref().unwrap().path,
            PathBuf::from("recovered")
        );
    }

    #[test]
    fn closing_cancels_without_waiting_for_a_late_native_like_result() {
        let mut model = PreviewModel::default();
        let (result, cancel, queued) = controlled(&mut model);
        model.close();
        assert!(cancel.is_cancelled());
        assert!(!model.open && !model.loading);
        result.send(Ok(data("late"))).unwrap();
        queued.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(model.poll().is_none());
        assert!(model.data.is_none() && model.error.is_none());
    }

    #[test]
    fn worker_panic_becomes_an_explicit_preview_error() {
        let mut model = PreviewModel::default();
        model.start(&Wake::new(|_| {}), |_| panic!("controlled preview failure"));
        finish(&mut model);
        assert!(model.open && model.data.is_none());
        assert!(
            model
                .error
                .as_deref()
                .is_some_and(|e| e.contains("preview") && e.contains("controlled preview failure"))
        );
    }

    #[test]
    fn open_previews_follow_plugin_revisions_without_reopening_closed_windows() {
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(r"..\..\plugins\samples\hex-view");
        let path = root.join("hex_view.wasm");
        let original = std::fs::read(&path).unwrap();
        let mut plugin = lucis_rover_plugins::Plugin::load(&root);
        assert!(plugin.ok().is_some(), "{:?}", plugin.error);
        plugin.manifest.as_mut().unwrap().previews[0].extensions = vec!["wasm".into()];
        let enabled = Snapshot::new(vec![plugin]);
        let disabled = Snapshot::default();
        let wake = Wake::new(|_| {});
        let mut model = PreviewModel::default();
        model.request(path.clone(), false, disabled.clone(), &wake);
        finish(&mut model);
        assert!(!matches!(
            &model.data.as_ref().unwrap().content,
            PreviewContent::Plugin(..)
        ));

        assert!(model.refresh_plugins(&enabled, false, &wake));
        finish(&mut model);
        assert!(matches!(
            &model.data.as_ref().unwrap().content,
            PreviewContent::Plugin(_, output) if !output.text.is_empty()
        ));
        assert!(!model.refresh_plugins(&enabled.clone(), false, &wake));
        assert!(model.refresh_plugins(&disabled, false, &wake));
        finish(&mut model);
        assert!(!matches!(
            &model.data.as_ref().unwrap().content,
            PreviewContent::Plugin(..)
        ));
        assert!(!model.refresh_plugins(&Snapshot::default(), false, &wake));

        model.close();
        assert!(!model.refresh_plugins(&enabled, false, &wake));
        assert!(!model.open && model.data.is_none());
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
}
