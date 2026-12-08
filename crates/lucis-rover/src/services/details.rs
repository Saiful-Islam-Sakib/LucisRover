//! Selection-scoped details loading without texture or renderer ownership.

use super::{
    listing_changes::{ListingRevisions, PaneListing},
    plugins::Snapshot,
    preview::{self, PreviewData},
    tasks::{CancelToken, LatestQuery, TaskError, Wake},
};
use std::{fs::Metadata, path::PathBuf};

pub(crate) struct DetailsData {
    pub(crate) preview: PreviewData,
    pub(crate) metadata: Result<Metadata, String>,
}

#[derive(Default)]
pub(crate) struct Details {
    path: Option<PathBuf>,
    data: Option<Result<DetailsData, String>>,
    query: LatestQuery<Result<DetailsData, String>>,
    reload: bool,
    observed: ListingRevisions,
    plugins: Snapshot,
}

impl Details {
    pub(crate) fn data(&self) -> Option<&Result<DetailsData, String>> {
        self.data.as_ref()
    }

    pub(crate) fn observe<'a>(&mut self, panes: impl IntoIterator<Item = &'a PaneListing>) {
        let changes = self.observed.update(panes);
        if self
            .path
            .as_deref()
            .is_some_and(|path| changes.affects(path))
        {
            self.query.cancel();
            self.reload = true;
        }
    }

    pub(crate) fn request(
        &mut self,
        path: Option<PathBuf>,
        plugins: Snapshot,
        wake: &Wake,
    ) -> bool {
        if !self.plugins.same_revision(&plugins) {
            self.plugins = plugins.clone();
            self.reload = true;
        }
        let Some(path) = path else {
            return self.clear();
        };
        let input = path.clone();
        self.request_using(path, wake, move |cancel| {
            if cancel.is_cancelled() {
                return Err("Details preview cancelled.".into());
            }
            let preview = preview::load(input.clone(), &plugins)?;
            if cancel.is_cancelled() {
                return Err("Details preview cancelled.".into());
            }
            let metadata = lucis_rover_ops::osfs::metadata(&input).map_err(|error| {
                format!(
                    "Couldn't read details metadata for {}: {error}",
                    input.display()
                )
            });
            if cancel.is_cancelled() {
                return Err("Details preview cancelled.".into());
            }
            Ok(DetailsData { preview, metadata })
        })
    }

    fn request_using(
        &mut self,
        path: PathBuf,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<DetailsData, String> + Send + 'static,
    ) -> bool {
        if self.path.as_ref() == Some(&path) && !self.reload {
            return false;
        }
        self.path = Some(path);
        self.data = None;
        self.reload = false;
        if let Err(error) = self.query.request("details-preview", wake, work) {
            self.failed(error);
        }
        true
    }

    pub(crate) fn clear(&mut self) -> bool {
        let changed = self.path.take().is_some();
        self.query.cancel();
        self.data = None;
        self.reload = false;
        changed
    }

    pub(crate) fn suspend(&mut self) {
        if self.path.is_some() && self.data.is_none() {
            self.query.cancel();
            self.reload = true;
        }
    }

    pub(crate) fn poll(&mut self) -> Vec<String> {
        let update = self.query.poll();
        let mut notices = Vec::new();
        if let Some(error) = update.retired_error {
            notices.push(format!("A retired details request failed: {error}"));
        }
        if let Some(result) = update.value {
            match result {
                Ok(data) => self.data = Some(data),
                Err(error) => notices.push(self.failed(error)),
            }
        }
        notices
    }

    fn failed(&mut self, error: TaskError) -> String {
        let message = format!("Couldn't load details: {error}");
        self.data = Some(Err(message.clone()));
        message
    }
}

#[cfg(test)]
mod tests;
