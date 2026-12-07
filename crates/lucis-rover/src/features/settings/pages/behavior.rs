//! Settings pages/behavior.

use super::super::widgets::{choice, section, toggle};
use crate::settings::{ClickMode, OpenFolders, Settings};
use crate::theme::Theme;
use eframe::egui::Ui;

pub(in crate::features::settings) fn behavior(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    section(ui, "Opening items", t);
    choice(
        ui,
        t,
        "Click items to",
        "",
        &mut s.click,
        &[
            (ClickMode::Double, "Double-click to open"),
            (ClickMode::Single, "Single-click to open"),
        ],
    );
    choice(
        ui,
        t,
        "Open folders in",
        "Applies to double-click and Enter",
        &mut s.open_folders,
        &[
            (OpenFolders::SameTab, "The same tab"),
            (OpenFolders::NewTab, "A new tab"),
            (OpenFolders::NewWindow, "A new window"),
        ],
    );
    section(ui, "Deleting", t);
    toggle(
        ui,
        t,
        "Use the Recycle Bin",
        "Off: Delete removes items permanently",
        &mut s.use_recycle_bin,
    );
    toggle(
        ui,
        t,
        "Confirm before deleting",
        "Ask before moving items to the Recycle Bin",
        &mut s.confirm_delete,
    );
}
