//! Quick-look loading and result ownership, independent of texture and text layout caches.

use std::path::PathBuf;

use crate::services::{
    highlight,
    preview::{self, PreviewContent, PreviewData},
    tasks::{self, CancelToken, Task},
    wake::Wake,
};

#[derive(Default)]
pub(super) struct PreviewModel {
    pub(super) open: bool,
    task: Option<Task<Result<PreviewData, String>>>,
    pub(super) loading: bool,
    pub(super) data: Option<PreviewData>,
    pub(super) error: Option<String>,
}

impl PreviewModel {
    fn start(
        &mut self,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<PreviewData, String> + Send + 'static,
    ) {
        self.task = None;
        self.open = true;
        self.loading = true;
        self.data = None;
        self.error = None;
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

    pub(super) fn request(
        &mut self,
        path: PathBuf,
        dark: bool,
        plugins: crate::services::plugins::Snapshot,
        wake: &Wake,
    ) {
        self.start(wake, move |cancel| {
            if cancel.is_cancelled() {
                return Err("Preview cancelled.".into());
            }
            let mut data = preview::load(path, &plugins)?;
            if cancel.is_cancelled() {
                return Err("Preview cancelled.".into());
            }
            if let PreviewContent::Text(text) = &mut data.content
                && let Some(spans) = highlight::spans(&data.path, text, dark)
            {
                data.content = PreviewContent::Code(std::mem::take(text), spans);
            }
            Ok(data)
        });
    }

    pub(super) fn poll(&mut self) -> Option<u64> {
        let task = self.task.as_mut()?;
        let id = task.generation();
        let result = task.try_take()?;
        self.task = None;
        self.loading = false;
        match result {
            Ok(Ok(data)) => {
                self.error = None;
                self.data = Some(data);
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
        self.task = None;
        self.open = false;
        self.loading = false;
        self.data = None;
        self.error = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::mpsc::{self, Receiver, Sender},
        time::{Duration, Instant},
    };

    fn data(name: &str) -> PreviewData {
        PreviewData {
            path: PathBuf::from(name),
            size: None,
            modified: None,
            content: PreviewContent::Info(name.into()),
            props: Vec::new(),
        }
    }

    type Controlled = (
        Sender<Result<PreviewData, String>>,
        CancelToken,
        Receiver<()>,
    );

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
}
