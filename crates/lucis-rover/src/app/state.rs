//! Window-owned resources, pane/tab state and shared accessors.

use eframe::egui;
use lucis_rover_core::pane::Pane;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

mod features;
mod navigation;
pub(super) mod persistence;
mod preferences;
mod presentation;
mod services;

pub(crate) use features::Features;
pub(crate) use navigation::{Navigation, Side, Tab, WindowNav};
pub(crate) use persistence::Persistence;
pub(crate) use preferences::Preferences;
pub(crate) use presentation::Presentation;
pub(crate) use services::Services;

pub(crate) const NOTICE_TIME: Duration = Duration::from_secs(6);

pub struct App {
    pub(crate) ctx: egui::Context,
    pub(crate) navigation: Navigation,
    pub(crate) features: Features,
    pub(crate) services: Services,
    pub(crate) preferences: Preferences,
    pub(crate) presentation: Presentation,
    pub(super) persistence: Persistence,
    /// File-manager windows besides the main one.
    pub(crate) windows: crate::app::windows::Windows,
    /// Start the current version again once this window has closed (after an update).
    pub(crate) restart_on_exit: bool,
    pub(super) snapshot: Option<crate::snapshot::Snapshot>,
}

impl App {
    // ---- accessors ------------------------------------------------------------

    pub(crate) fn pane(&self, side: usize) -> &Pane {
        self.navigation.pane(side)
    }

    pub(crate) fn pane_mut(&mut self, side: usize) -> &mut Pane {
        self.navigation.pane_mut(side)
    }

    /// The active tab's folder; `None` on This PC, Network and computer pages, which have no
    /// folder to act in.
    pub(crate) fn current(&self, side: usize) -> Option<PathBuf> {
        self.navigation.current(side)
    }

    /// The active tab's address, including the This PC page.
    pub(crate) fn location(&self, side: usize) -> Option<PathBuf> {
        self.navigation.location(side)
    }

    pub(crate) fn visible_sides(&self) -> std::ops::Range<usize> {
        self.navigation.visible_sides()
    }

    pub(crate) fn notify(&mut self, text: impl Into<String>) {
        let text = text.into();
        lucis_rover_services::log!(Information, "Notice: {text}");
        self.presentation.notice = Some((text, Instant::now()));
        self.presentation.notice_window = self.windows.routing.origin();
    }
}
