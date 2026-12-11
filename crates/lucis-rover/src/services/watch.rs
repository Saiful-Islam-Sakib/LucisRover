//! egui adapter for the headless per-folder change watcher.

use std::path::Path;

use eframe::egui;
use lucis_rover_services::watch::{FolderWatch as HeadlessFolderWatch, WatchPoll};

pub struct FolderWatch {
    inner: HeadlessFolderWatch,
    /// Set when the folder can't be watched (some network shares).
    pub unavailable: bool,
}

impl FolderWatch {
    pub fn new() -> Self {
        Self {
            inner: HeadlessFolderWatch::new(),
            unavailable: false,
        }
    }

    pub fn follow(&mut self, path: Option<&Path>, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.inner.follow(path, move |delay| {
            ctx.request_repaint_after(delay);
        });
        self.unavailable = self.inner.unavailable;
    }

    #[allow(dead_code)]
    pub fn release(&mut self) {
        self.inner.release();
    }

    pub fn take_due(&mut self, ctx: &egui::Context) -> bool {
        match self.inner.take_due() {
            WatchPoll::Changed => true,
            WatchPoll::Wait(delay) => {
                ctx.request_repaint_after(delay);
                false
            }
            WatchPoll::Idle => false,
        }
    }
}
