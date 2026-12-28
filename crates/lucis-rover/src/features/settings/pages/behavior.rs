//! Settings pages/behavior.

use super::super::widgets::{choice, row, section, slider_row, toggle};
use crate::settings::{ClickMode, OpenFolders, Settings};
use crate::theme::Theme;
use eframe::egui;
use eframe::egui::Ui;

/// Returns whether Open logs folder was chosen.
pub(in crate::features::settings) fn behavior(ui: &mut Ui, s: &mut Settings, t: &Theme) -> bool {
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
    section(ui, "Undo history", t);
    row(
        ui,
        t,
        "Operations to keep",
        "The oldest are forgotten first",
        |ui| {
            ui.spacing_mut().slider_width = 150.0;
            ui.add(egui::Slider::new(&mut s.history_entries, 10..=1000));
        },
    );
    slider_row(
        ui,
        t,
        "Largest saved size",
        "Undo information for very large operations is dropped first",
        &mut s.history_mb,
        1..=48,
        " MB",
    );
    row(
        ui,
        t,
        "Forget operations after",
        "Slide to 0 to keep them however old",
        |ui| {
            ui.spacing_mut().slider_width = 150.0;
            ui.add(
                egui::Slider::new(&mut s.history_days, 0..=365).custom_formatter(|days, _| {
                    match days as u16 {
                        0 => "Never".into(),
                        1 => "1 day".into(),
                        n => format!("{n} days"),
                    }
                }),
            );
        },
    );
    section(ui, "Logs", t);
    let levels = lucis_rover_services::logging::Level::ALL.map(|level| (level, level.label()));
    choice(
        ui,
        t,
        "Log detail",
        "What goes into the log files used to investigate problems. File paths are written only at Verbose.",
        &mut s.log_level,
        &levels,
    );
    slider_row(
        ui,
        t,
        "Keep monthly log archives for",
        "Each month's logs are zipped; older archives are deleted. Logs and archives stay under 500 MB.",
        &mut s.log_archive_months,
        1..=120,
        " months",
    );
    let mut open_logs = false;
    row(
        ui,
        t,
        "Log files",
        "LucisRover_<date>.log in %LOCALAPPDATA%\\LucisRover\\logs",
        |ui| {
            open_logs = ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::FOLDER_OPEN,
                    "Open logs folder",
                ))
                .clicked();
        },
    );
    section(ui, "Windows behavior", t);
    toggle(
        ui,
        t,
        "Warn when Windows long paths are off",
        "Show a one-time notice that external programs may not support paths over 260 characters",
        &mut s.warn_long_paths,
    );
    open_logs
}
