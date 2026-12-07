//! Settings pages/views.

use super::super::widgets::{choice, section, toggle};
use crate::settings::{Settings, ViewMode};
use crate::theme::Theme;
use eframe::egui::Ui;

pub(in crate::features::settings) fn views(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    section(ui, "Layout", t);
    let options: Vec<(ViewMode, &str)> = ViewMode::ALL.iter().map(|v| (*v, v.label())).collect();
    choice(
        ui,
        t,
        "Default view",
        "Used for folders you haven't customized",
        &mut s.default_view,
        &options,
    );
    choice(
        ui,
        t,
        "Columns in column view",
        "How many folders column view shows side by side",
        &mut s.column_count,
        &[(2, "2"), (3, "3"), (4, "4"), (5, "5"), (6, "6")],
    );
    toggle(
        ui,
        t,
        "Remember each folder's view",
        "Keep sort, grouping and layout per folder",
        &mut s.remember_views,
    );
    section(ui, "Sorting", t);
    toggle(
        ui,
        t,
        "Folders first",
        "List folders before files when sorting",
        &mut s.folders_first,
    );
    toggle(
        ui,
        t,
        "Natural number order",
        "Sort \"file2\" before \"file10\"",
        &mut s.natural_sort,
    );
}
