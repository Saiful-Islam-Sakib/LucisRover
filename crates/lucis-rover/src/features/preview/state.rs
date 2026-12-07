//! Quick-look loading and result ownership, independent of texture and text layout caches.

use std::{path::PathBuf, sync::mpsc::Sender, thread};

use crate::{
    app::Msg,
    services::{
        highlight,
        preview::{self, PreviewContent, PreviewData},
        wake::Wake,
    },
};

#[derive(Default)]
pub(super) struct PreviewModel {
    pub(super) open: bool,
    request_id: u64,
    pub(super) loading: bool,
    pub(super) data: Option<PreviewData>,
    pub(super) error: Option<String>,
}

impl PreviewModel {
    fn begin(&mut self) -> u64 {
        self.request_id = self.request_id.wrapping_add(1);
        self.open = true;
        self.loading = true;
        self.data = None;
        self.error = None;
        self.request_id
    }

    pub(super) fn request(&mut self, path: PathBuf, tx: Sender<Msg>, dark: bool, wake: &Wake) {
        let id = self.begin();
        let wake = wake.clone();
        thread::spawn(move || {
            let result = preview::load(path).map(|mut data| {
                if let PreviewContent::Text(text) = &mut data.content
                    && let Some(spans) = highlight::spans(&data.path, text, dark)
                {
                    data.content = PreviewContent::Code(std::mem::take(text), spans);
                }
                data
            });
            if tx.send(Msg::PreviewCompleted(id, result)).is_ok() {
                wake.request();
            }
        });
    }

    pub(super) fn complete(&mut self, id: u64, result: Result<PreviewData, String>) -> bool {
        if id != self.request_id {
            return false;
        }
        self.loading = false;
        match result {
            Ok(data) => {
                self.error = None;
                self.data = Some(data);
            }
            Err(error) => {
                self.data = None;
                self.error = Some(error);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(name: &str) -> PreviewData {
        PreviewData {
            path: PathBuf::from(name),
            size: None,
            modified: None,
            content: PreviewContent::Info(name.into()),
            props: Vec::new(),
        }
    }

    #[test]
    fn generations_filter_stale_results_and_reset_each_request() {
        let mut model = PreviewModel::default();
        let old = model.begin();
        let current = model.begin();
        assert!(!model.complete(old, Ok(data("old"))));
        assert!(model.loading && model.data.is_none() && model.open);
        assert!(model.complete(current, Ok(data("current"))));
        assert_eq!(model.data.as_ref().unwrap().path, PathBuf::from("current"));

        let next = model.begin();
        assert!(model.loading && model.data.is_none() && model.error.is_none());
        assert!(!model.complete(current, Err("stale failure".into())));
        assert!(model.loading && model.error.is_none());
        assert!(model.complete(next, Err("current failure".into())));
        assert!(!model.loading && model.data.is_none());
        assert_eq!(model.error.as_deref(), Some("current failure"));
    }
}
