use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use crate::services::{
    preview::markdown::{
        Document, Markdown,
        images::{self, Load},
    },
    tasks::{self, CancelToken, Task},
    wake::Wake,
};

pub(in crate::features::preview) struct Session {
    pub(super) source: bool,
    markdown: Result<Markdown, String>,
    html_approved: bool,
    slots: HashMap<String, Slot>,
    approvals: HashSet<String>,
    task: Option<(String, Task<Result<Load, String>>)>,
}

pub(super) enum Slot {
    Loading,
    AwaitingApproval,
    Ready(Option<image::RgbaImage>),
    Error(String),
}

impl Session {
    pub(in crate::features::preview) fn new(markdown: Result<Markdown, String>) -> Self {
        Self {
            source: false,
            markdown,
            html_approved: false,
            slots: HashMap::new(),
            approvals: HashSet::new(),
            task: None,
        }
    }

    pub(in crate::features::preview) fn is_source(&self) -> bool {
        self.source
    }

    pub(in crate::features::preview) fn rendered(&self) -> bool {
        !self.source && self.document().is_ok()
    }

    pub(in crate::features::preview) fn loading_image(&self) -> bool {
        self.task.is_some()
    }

    pub(super) fn document(&self) -> Result<&Document, &str> {
        let markdown = self.markdown.as_ref().map_err(String::as_str)?;
        if self.html_approved
            && let Some(approved) = &markdown.approved
        {
            approved.as_ref().map_err(String::as_str)
        } else {
            Ok(&markdown.initial)
        }
    }

    pub(super) fn can_render_html(&self) -> bool {
        !self.html_approved
            && self
                .markdown
                .as_ref()
                .is_ok_and(|markdown| markdown.approved.is_some())
    }

    pub(super) fn render_html(&mut self) {
        self.html_approved = true;
    }

    pub(super) fn slot(&self, src: &str) -> Option<&Slot> {
        self.slots.get(src)
    }

    pub(super) fn can_approve_all(&self) -> bool {
        self.document().is_ok_and(|doc| {
            doc.images.iter().any(|src| {
                !self.approvals.contains(src)
                    && matches!(self.slot(src), Some(Slot::AwaitingApproval))
            })
        })
    }

    pub(super) fn approve(&mut self, src: Option<String>) {
        if let Some(src) = src {
            self.approvals.insert(src);
        } else if let Ok(doc) = self.document() {
            let images = doc.images.clone();
            self.approvals.extend(images);
        }
    }

    pub(super) fn take_decoded(&mut self) -> impl Iterator<Item = (&str, image::RgbaImage)> {
        self.slots.iter_mut().filter_map(|(src, slot)| match slot {
            Slot::Ready(image) => image.take().map(|pixels| (src.as_str(), pixels)),
            _ => None,
        })
    }

    pub(in crate::features::preview) fn poll(&mut self, path: &Path, wake: &Wake) {
        if let Some((src, task)) = &mut self.task {
            let Some(result) = task.try_take() else {
                return;
            };
            let slot = match result {
                Ok(Ok(Load::ApprovalRequired)) => Slot::AwaitingApproval,
                Ok(Ok(Load::Ready(image))) => Slot::Ready(Some(image)),
                Ok(Err(error)) => Slot::Error(error),
                Err(error) => Slot::Error(error.to_string()),
            };
            self.slots.insert(src.clone(), slot);
            self.task = None;
        }
        if self.source {
            return;
        }
        let Ok(document) = self.document() else {
            return;
        };
        let Some(src) = document
            .images
            .iter()
            .find(|src| {
                self.slot(src).is_none()
                    || (self.approvals.contains(*src)
                        && matches!(self.slot(src), Some(Slot::AwaitingApproval)))
            })
            .cloned()
        else {
            return;
        };
        let approved = self.approvals.contains(&src);
        // Check the locality of every filesystem path even after "load all", so eligible
        // local paths still use the same no-follow reader.
        let path = path.to_path_buf();
        let target = src.clone();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let slot = match tasks::spawn("markdown-image", wake, cancel, move || match images::load(
            &path,
            &target,
            false,
            &worker_cancel,
        )? {
            Load::ApprovalRequired if approved => {
                images::load(&path, &target, true, &worker_cancel)
            }
            result => Ok(result),
        }) {
            Ok(task) => {
                self.task = Some((src.clone(), task));
                Slot::Loading
            }
            Err(error) => {
                wake.request();
                Slot::Error(error.to_string())
            }
        };
        self.slots.insert(src, slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_all_only_covers_images_in_the_current_html_mode() {
        let doc = "![A](https://example.test/a)\n\n<img src=\"https://example.test/hidden\">";
        let mut session = Session::new(Markdown::parse(doc));
        session.approve(None);
        session.render_html();
        assert!(session.approvals.contains("https://example.test/a"));
        assert!(!session.approvals.contains("https://example.test/hidden"));
        session.approve(Some("https://example.test/hidden".into()));
        assert!(session.approvals.contains("https://example.test/hidden"));
        let next = Session::new(Markdown::parse(doc));
        assert!(next.approvals.is_empty() && next.can_render_html() && next.rendered());
    }
}
