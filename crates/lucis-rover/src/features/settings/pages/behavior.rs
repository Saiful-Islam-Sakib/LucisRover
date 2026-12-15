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
        "Show Recycle Bin controls",
        "Show dedicated Recycle Bin actions in Find Duplicates and Disk Usage. Delete still recycles when possible.",
        &mut s.show_recycle_bin_controls,
    );
    toggle(
        ui,
        t,
        "Confirm before deleting",
        "Ask before moving items to the Recycle Bin",
        &mut s.confirm_delete,
    );
    toggle(
        ui,
        t,
        "Confirm permanent deletion",
        "Ask before Shift+Delete; disabling this does not disable Recycle Bin fallback prompts",
        &mut s.confirm_permanent_delete,
    );
    section(ui, "Windows behavior", t);
    toggle(
        ui,
        t,
        "Warn when Windows long paths are off",
        "Show a one-time notice that external programs may not support paths over 260 characters",
        &mut s.warn_long_paths,
    );
}
