//! Settings pages/startup.

use super::super::widgets::{choice, section, toggle};
use crate::settings::{Reopen, Settings, Startup};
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
    choice(
        ui,
        t,
        "Opening Lucis Rover again",
        "While a window is open: from Start, a shortcut or another program. Opening folders in a new window (Behavior) always opens one.",
        &mut s.reopen,
        &[
            (Reopen::NewTab, "New tab"),
            (Reopen::NewWindow, "New window"),
        ],
    );
}
