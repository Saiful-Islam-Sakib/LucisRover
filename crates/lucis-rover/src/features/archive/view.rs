//! Shared read-only archive content for the standalone window and normal tabs.

use eframe::egui::{self, RichText};

pub(crate) use super::state::ArchiveState;

pub(super) enum Action {
    Enter(String),
    Select(usize),
    Up,
    Open(String),
    ExtractAll,
    Refresh,
}

#[derive(Default)]
pub(super) struct Outcome {
    pub(super) close: bool,
    pub(super) action: Option<Action>,
}

pub(super) fn show(ctx: &egui::Context, archive: &ArchiveState) -> Outcome {
    if !archive.open {
        return Outcome::default();
    }
    let mut action = None;
    let kind = archive
        .path()
        .and_then(crate::archive::format)
        .map_or("archive", |f| f.label());
    let open = crate::ui::widgets::tool_window(
        ctx,
        "archive-browser",
        &format!("Browse {kind} archive"),
        [760.0, 620.0],
        [480.0, 360.0],
        None,
        |ui| action = contents(ui, archive, false),
    );
    Outcome {
        close: !open,
        action,
    }
}

pub(super) fn contents(ui: &mut egui::Ui, archive: &ArchiveState, in_tab: bool) -> Option<Action> {
    egui::Frame::NONE
        .inner_margin(12.0)
        .show(ui, |ui| contents_inner(ui, archive, in_tab))
        .inner
}

fn contents_inner(ui: &mut egui::Ui, archive: &ArchiveState, in_tab: bool) -> Option<Action> {
    let mut action = None;
    let prefix = archive.prefix();
    if in_tab {
        ui.heading("Read-only archive");
    }
    if let Some(path) = archive.path() {
        ui.add(
            egui::Label::new(RichText::new(path.display().to_string()).strong())
                .truncate()
                .show_tooltip_when_elided(false),
        )
        .on_hover_text(path.display().to_string());
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                in_tab || !prefix.is_empty(),
                crate::ui::widgets::icon_text(crate::theme::glyph::UP, "Up"),
            )
            .clicked()
        {
            action = Some(Action::Up);
        }
        if archive.loading() {
            ui.spinner();
            ui.label("Reading archive…");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if in_tab {
                if ui
                    .add_enabled(
                        !archive.loading(),
                        crate::ui::widgets::icon_text(crate::theme::glyph::REFRESH, "Refresh"),
                    )
                    .clicked()
                {
                    action = Some(Action::Refresh);
                }
            } else if ui
                .add_enabled(
                    !archive.loading(),
                    crate::ui::widgets::icon_text(crate::theme::glyph::ZIP, "Extract all"),
                )
                .on_hover_text("Extract into a new folder next to the archive")
                .clicked()
            {
                action = Some(Action::ExtractAll);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("/{prefix}")).color(ui.visuals().weak_text_color()),
                    )
                    .truncate()
                    .show_tooltip_when_elided(false),
                )
                .on_hover_text(format!("Folder inside the archive: /{prefix}"));
            });
        });
    });
    if let Some(error) = &archive.error
        && crate::ui::widgets::inline_error(ui, "This archive couldn't be read", error)
    {
        action = Some(Action::Refresh);
    }
    let footer: egui::WidgetText = RichText::new(if in_tab {
        "Double-click or press Enter to browse a folder or open a temporary file copy. The archive isn't modified."
    } else {
        "Click a folder to browse; double-click a file to open a temporary copy. The archive isn't modified."
    }).small().weak().into();
    let footer = footer.into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        ui.available_width(),
        egui::TextStyle::Small,
    );
    if let (Some(listing), Some(catalog)) = (&archive.listing, &archive.catalog) {
        let mut summary = match listing.entries.len() {
            1 => "1 item".to_owned(),
            count => format!("{count} items"),
        };
        if catalog.skipped > 0 {
            summary.push_str(&format!(
                " · {} unsafe path(s) or link(s) skipped",
                catalog.skipped
            ));
        }
        if listing.truncated {
            summary.push_str(" · listing incomplete (archive/folder limit reached)");
        }
        ui.label(summary);
        let row_height = ui.spacing().interact_size.y.max(
            ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y,
        );
        let footer_space = footer.size().y + 3.0 * ui.spacing().item_spacing.y + 6.0;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("archive-list", archive.path(), &prefix))
            .max_height((ui.available_height() - footer_space).max(row_height));
        if in_tab && archive.scroll_to_selected {
            scroll = scroll.vertical_scroll_offset(
                archive.selected as f32 * (row_height + ui.spacing().item_spacing.y),
            );
        }
        scroll.show_rows(ui, row_height, listing.entries.len(), |ui, rows| {
            for index in rows {
                let entry = &listing.entries[index];
                ui.horizontal(|ui| {
                    ui.set_min_height(row_height);
                    let icon = if entry.is_dir { "📁" } else { "📄" };
                    let size_width = if entry.size.is_some() { 84.0 } else { 0.0 };
                    let name_width =
                        (ui.available_width() - size_width - ui.spacing().item_spacing.x).max(1.0);
                    let response = ui
                        .add_sized(
                            [name_width, row_height],
                            egui::Button::selectable(in_tab && archive.selected == index, "")
                                .left_text(format!("{icon} {}", entry.name))
                                .truncate(),
                        )
                        .on_hover_text(&entry.name);
                    if (entry.is_dir && !in_tab && response.clicked()) || response.double_clicked()
                    {
                        action = Some(if entry.is_dir {
                            Action::Enter(entry.name.clone())
                        } else {
                            Action::Open(format!("{prefix}{}", entry.name))
                        });
                    } else if in_tab && response.clicked() {
                        action = Some(Action::Select(index));
                    }
                    if let Some(size) = entry.size {
                        ui.label(RichText::new(lucis_rover_core::format::format_size(size)).weak());
                    }
                });
            }
        });
    }
    ui.separator();
    ui.label(footer);
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{ArchiveEntry, ArchiveListing, Catalog};
    use lucis_rover_core::provider::ArchiveLocation;
    use std::sync::Arc;

    #[test]
    fn long_archive_names_do_not_expand_narrow_panes() {
        let mut archive = ArchiveState::deferred(ArchiveLocation::root(
            format!("{}.zip", "long-archive-".repeat(40)).into(),
        ));
        archive.catalog = Some(Arc::new(Catalog::default()));
        archive.listing = Some(ArchiveListing {
            entries: vec![ArchiveEntry {
                name: "long-file-name-".repeat(100),
                is_dir: false,
                size: Some(1234),
            }],
            truncated: false,
        });
        for in_tab in [false, true] {
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_max_size(egui::vec2(320.0, 400.0));
                let right = ui.max_rect().right();
                contents(ui, &archive, in_tab);
                assert!(ui.min_rect().right() <= right + 1.0, "{:?}", ui.min_rect());
            });
            output.textures_delta.clear();
        }
    }

    #[test]
    fn long_archive_listings_leave_the_footer_inside_the_content_bounds() {
        for (in_tab, size) in [
            (true, egui::vec2(760.0, 620.0)),
            (false, egui::vec2(760.0, 620.0)),
            (true, egui::vec2(320.0, 400.0)),
            (false, egui::vec2(320.0, 400.0)),
        ] {
            let mut archive = ArchiveState::deferred(ArchiveLocation::root("owned.zip".into()));
            archive.catalog = Some(Arc::new(Catalog::default()));
            archive.listing = Some(ArchiveListing {
                entries: (0..512)
                    .map(|index| ArchiveEntry {
                        name: format!("entry-{index:05}.txt"),
                        is_dir: false,
                        size: Some(0),
                    })
                    .collect(),
                truncated: false,
            });
            archive.select(511);
            archive.scroll_to_selected = true;
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_max_size(size);
                let bottom = ui.max_rect().bottom();
                contents(ui, &archive, in_tab);
                assert!(
                    ui.min_rect().bottom() <= bottom,
                    "archive footer overflowed its viewport: {} > {bottom}",
                    ui.min_rect().bottom()
                );
            });
            output.textures_delta.clear();
        }
    }
}
