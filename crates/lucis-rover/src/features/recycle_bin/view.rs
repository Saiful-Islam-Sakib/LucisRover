//! The Recycle Bin page (toolbar, list of deleted items) and its confirmation dialog.

use super::state::{Confirm, RecycleBin, deleted_at, total_size};
use crate::{
    fonts,
    theme::{self, Theme, glyph},
    ui::widgets::{
        Severity, busy_ring, danger_button, empty_state, ghost_button, inline_error, message_bar,
    },
};
use eframe::egui::{
    self, Align, FontId, Id, Key, Layout, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Ui, Vec2,
};
use lucis_rover_core::{
    format::{format_size, format_time},
    path::display_path,
};
use lucis_rover_platform::fs::recycle::list::BinItem;
use std::path::PathBuf;

pub(super) enum Act {
    Refresh,
    SelectAll,
    Click(usize, bool, bool),
    /// Select only this row, for a right-click on an unselected one.
    Only(usize),
    Restore(Vec<PathBuf>),
    AskDelete(Vec<PathBuf>),
    AskEmpty,
}

fn name_of(item: &BinItem) -> String {
    item.original
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| display_path(&item.original))
}

fn location_of(item: &BinItem) -> String {
    item.original.parent().map(display_path).unwrap_or_default()
}

/// What Empty will delete; "All" only reads right for more than one item.
fn empty_detail(n: usize, size: &str) -> String {
    let what = if n == 1 {
        format!("The 1 item ({size}) in the Recycle Bin")
    } else {
        format!("All {} ({size}) on every drive", items(n))
    };
    format!("{what} will be deleted for good. This can't be undone.")
}

fn items(n: usize) -> String {
    if n == 1 {
        "1 item".to_owned()
    } else {
        format!("{n} items")
    }
}

/// Rows that match the pane's type-to-filter text, as indexes into `bin.items`.
pub(super) fn visible(bin: &RecycleBin, filter: &str) -> Vec<usize> {
    (0..bin.items.len())
        .filter(|&i| {
            filter.is_empty()
                || name_of(&bin.items[i]).to_lowercase().contains(filter)
                || location_of(&bin.items[i]).to_lowercase().contains(filter)
        })
        .collect()
}

pub(super) fn page(ui: &mut Ui, bin: &RecycleBin, t: &Theme, filter: &str) -> Option<Act> {
    let mut act = None;
    let selected: Vec<PathBuf> = bin.chosen().into_iter().map(|item| item.info).collect();
    egui::Frame::NONE
        .inner_margin(Margin {
            left: 25,
            right: 25,
            top: 2,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let some = !selected.is_empty();
                if theme::command_button(ui, Some(glyph::UNDO), "Restore", false, false, some)
                    .on_hover_text("Put the selected items back where they were deleted from")
                    .clicked()
                {
                    act = Some(Act::Restore(selected.clone()));
                }
                if theme::command_button(
                    ui,
                    Some(glyph::DELETE),
                    "Delete permanently",
                    false,
                    false,
                    some,
                )
                .clicked()
                {
                    act = Some(Act::AskDelete(selected.clone()));
                }
                theme::vsep(ui);
                let any = !bin.items.is_empty();
                if theme::command_button(
                    ui,
                    Some(glyph::SELECT_ALL),
                    "Select all",
                    false,
                    false,
                    any,
                )
                .clicked()
                {
                    act = Some(Act::SelectAll);
                }
                if theme::command_button(
                    ui,
                    Some(glyph::CLEAR),
                    "Empty Recycle Bin",
                    false,
                    false,
                    any,
                )
                .clicked()
                {
                    act = Some(Act::AskEmpty);
                }
                if theme::command_button(ui, Some(glyph::REFRESH), "Refresh", false, false, true)
                    .on_hover_text("Read the Recycle Bin again (F5)")
                    .clicked()
                {
                    act = Some(Act::Refresh);
                }
                if bin.is_loading() {
                    busy_ring(ui, 12.0);
                }
            });
            ui.add_space(theme::space::S);
            if let Some(error) = &bin.error
                && inline_error(ui, "The Recycle Bin couldn't be read", error)
            {
                act = Some(Act::Refresh);
            }
            if let Some(first) = bin.warnings.first() {
                let more = bin.warnings.len() - 1;
                let text = if more == 0 {
                    format!("Part of the Recycle Bin couldn't be read: {first}")
                } else {
                    format!("Part of the Recycle Bin couldn't be read: {first} (and {more} more)")
                };
                message_bar(ui, Severity::Warning, text);
            }
        });
    if !bin.loaded {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.2);
            ui.allocate_ui(egui::vec2(280.0, 0.0), |ui| {
                crate::ui::widgets::progress_row(ui, "Reading the Recycle Bin…", None, "")
            });
        });
        return act;
    }
    if bin.items.is_empty() {
        ui.add_space(40.0);
        empty_state(
            ui,
            t,
            "The Recycle Bin is empty",
            "Deleted files and folders from every drive appear here.",
        );
        return act;
    }
    let rows = visible(bin, filter);
    if rows.is_empty() {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(format!("Nothing matches \"{filter}\"")).color(t.muted));
        });
        return act;
    }

    // Columns: name, original location, date deleted, size.
    let header = |ui: &mut Ui| -> [Rect; 4] {
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), t.row), Sense::hover());
        columns(rect)
    };
    egui::Frame::NONE
        .inner_margin(Margin::symmetric(25, 0))
        .show(ui, |ui| {
            let cols = header(ui);
            let font = FontId::new(t.small(), fonts::semibold());
            for (col, label) in
                cols.iter()
                    .zip(["Name", "Original location", "Date deleted", "Size"])
            {
                let right = label == "Size";
                theme::paint_text(ui, *col, label, font.clone(), t.muted, right);
            }
            let r = ui.min_rect();
            ui.painter()
                .hline(r.x_range(), r.bottom(), egui::Stroke::new(1.0, t.line));
        });
    let ctrl_shift = ui.ctx().input(|i| (i.modifiers.command, i.modifiers.shift));
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show_rows(ui, t.row, rows.len(), |ui, range| {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(25, 0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for &i in &rows[range] {
                        let item = &bin.items[i];
                        row(
                            ui,
                            t,
                            item,
                            bin.is_selected(item),
                            i,
                            ctrl_shift,
                            &selected,
                            &mut act,
                        );
                    }
                });
        });
    act
}

fn columns(rect: Rect) -> [Rect; 4] {
    let w = rect.width();
    let size_w = 90.0f32.min(w * 0.15);
    let date_w = 150.0f32.min(w * 0.22);
    let name_w = (w - size_w - date_w) * 0.4;
    let x0 = rect.left() + 8.0;
    let x1 = rect.left() + name_w;
    let x2 = rect.right() - size_w - date_w;
    let x3 = rect.right() - size_w;
    let col = |a: f32, b: f32| Rect::from_x_y_ranges(a..=b - 12.0, rect.y_range());
    [col(x0, x1), col(x1, x2), col(x2, x3), col(x3, rect.right())]
}

#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut Ui,
    t: &Theme,
    item: &BinItem,
    selected: bool,
    i: usize,
    (ctrl, shift): (bool, bool),
    chosen: &[PathBuf],
    act: &mut Option<Act>,
) {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), t.row), Sense::click());
    let name = name_of(item);
    let resp = resp.button_role_selected(&name, selected);
    if selected {
        theme::gloss_fill(ui.painter(), rect, 5.0, t.accent_soft, t);
    } else {
        theme::hover_fill(ui, rect, &resp, t, 5);
    }
    let cols = columns(rect);
    let icon = if item.is_dir {
        glyph::FOLDER_FILL
    } else {
        glyph::DOCUMENT
    };
    let icon_color = if item.is_dir { t.folder } else { t.muted };
    theme::paint_glyph(
        ui,
        Pos2::new(cols[0].left() + 8.0, rect.center().y),
        icon,
        15.0,
        icon_color,
    );
    let font = FontId::proportional(t.font);
    let name_rect = Rect::from_x_y_ranges(cols[0].left() + 26.0..=cols[0].right(), rect.y_range());
    theme::paint_text(ui, name_rect, &name, font.clone(), t.text, false);
    let location = location_of(item);
    theme::paint_text(ui, cols[1], &location, font.clone(), t.muted, false);
    let when = deleted_at(item.deleted)
        .map(format_time)
        .unwrap_or_default();
    theme::paint_text(ui, cols[2], &when, font.clone(), t.muted, false);
    theme::paint_text(ui, cols[3], &format_size(item.size), font, t.muted, true);
    let resp = resp.on_hover_text(display_path(&item.original));
    if resp.clicked() {
        *act = Some(Act::Click(i, ctrl, shift));
    }
    if resp.secondary_clicked() && !selected {
        *act = Some(Act::Only(i));
    }
    resp.context_menu(|ui| {
        // The menu acts on the selection, or on this row when it wasn't selected.
        let targets = if selected {
            chosen.to_vec()
        } else {
            vec![item.info.clone()]
        };
        if ui
            .add(crate::ui::widgets::icon_text(glyph::UNDO, "Restore"))
            .clicked()
        {
            *act = Some(Act::Restore(targets.clone()));
        }
        if ui
            .add(crate::ui::widgets::icon_text(
                glyph::DELETE,
                "Delete permanently…",
            ))
            .clicked()
        {
            *act = Some(Act::AskDelete(targets));
        }
    });
}

/// Accessible row: a selectable list item named after the deleted item.
trait RowRole {
    fn button_role_selected(self, name: &str, selected: bool) -> Self;
}

impl RowRole for egui::Response {
    fn button_role_selected(self, name: &str, selected: bool) -> Self {
        self.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, name)
        });
        self
    }
}

/// The confirmation for a permanent deletion; `Some(true)` to go ahead.
pub(super) fn confirm_dialog(
    ctx: &egui::Context,
    confirm: &Confirm,
    bin: &RecycleBin,
) -> Option<bool> {
    let t = Theme::get(ctx);
    let targets: Vec<BinItem> = match confirm {
        Confirm::Delete(infos) => bin.pick(infos),
        Confirm::Empty => bin.items.clone(),
    };
    let size = format_size(total_size(&targets));
    let (title, detail, action) = match confirm {
        Confirm::Delete(_) if targets.len() == 1 => (
            format!("Permanently delete \"{}\"?", name_of(&targets[0])),
            format!(
                "It ({size}) will be removed from the Recycle Bin for good. This can't be undone."
            ),
            "Delete permanently",
        ),
        Confirm::Delete(_) => (
            format!("Permanently delete {}?", items(targets.len())),
            format!(
                "They ({size}) will be removed from the Recycle Bin for good. This can't be undone."
            ),
            "Delete permanently",
        ),
        Confirm::Empty => (
            "Empty the Recycle Bin?".to_owned(),
            empty_detail(targets.len(), &size),
            "Empty Recycle Bin",
        ),
    };
    let mut choice = None;
    let modal = crate::ui::widgets::modal(ctx, Id::unique("recycle-bin-confirm")).show(ctx, |ui| {
        ui.set_max_width(440.0);
        ui.heading(title);
        ui.add_space(theme::space::L);
        ui.label(RichText::new(detail).color(t.muted));
        if targets.is_empty() {
            ui.add_space(theme::space::M);
            message_bar(
                ui,
                Severity::Info,
                "These items are no longer in the Recycle Bin.",
            );
        }
        ui.add_space(theme::space::XL);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ghost_button(ui, &t, None, "Cancel", false).clicked() {
                choice = Some(false);
            }
            ui.add_enabled_ui(!targets.is_empty(), |ui| {
                if danger_button(ui, &t, glyph::DELETE, action).clicked() {
                    choice = Some(true);
                }
            });
        });
    });
    if ctx.input(|i| i.key_pressed(Key::Escape)) || modal.should_close() {
        choice = choice.or(Some(false));
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(original: &str) -> BinItem {
        BinItem {
            original: PathBuf::from(original),
            deleted: 0,
            size: 0,
            is_dir: false,
            info: PathBuf::from(format!("{original}.i")),
            data: PathBuf::from(format!("{original}.r")),
        }
    }

    #[test]
    fn filter_matches_name_or_original_folder() {
        let mut bin = RecycleBin::default();
        bin.items = vec![item(r"C:\Work\Report.docx"), item(r"D:\Photos\cat.jpg")];
        assert_eq!(visible(&bin, ""), [0, 1]);
        assert_eq!(visible(&bin, "report"), [0]);
        assert_eq!(visible(&bin, "photos"), [1]);
        assert!(visible(&bin, "zzz").is_empty());
        assert_eq!(name_of(&bin.items[1]), "cat.jpg");
        assert_eq!(location_of(&bin.items[1]), r"D:\Photos");
    }

    #[test]
    fn empty_wording_fits_the_count() {
        assert_eq!(
            empty_detail(1, "3 B"),
            "The 1 item (3 B) in the Recycle Bin will be deleted for good. This can't be undone."
        );
        assert_eq!(
            empty_detail(2, "6 B"),
            "All 2 items (6 B) on every drive will be deleted for good. This can't be undone."
        );
    }
}
