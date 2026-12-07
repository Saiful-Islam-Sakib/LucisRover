//! Settings pages/startup.

use super::super::widgets::{choice, section, toggle};
use crate::settings::{Settings, Startup};
use crate::theme::Theme;
use eframe::egui::Ui;

pub(in crate::features::settings) fn startup(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    section(ui, "When the app starts", t);
    choice(
        ui,
        t,
        "Open to",
        "Used when no tabs are restored",
        &mut s.startup,
        &[
            (Startup::Home, "Home folder"),
            (Startup::ThisPc, "This PC"),
            (Startup::LastFolder, "Last folder"),
        ],
    );
    toggle(
        ui,
        t,
        "Restore previous tabs",
        "Reopen the tabs and split layout from last time",
        &mut s.restore_tabs,
    );
}
