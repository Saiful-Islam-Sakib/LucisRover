use super::*;
use crate::cloud::SnapshotChoice;

pub(in crate::features::cloud) enum RecoveryAction {
    Apply,
    Cancel,
}

pub(in crate::features::cloud) fn show(
    ctx: &egui::Context,
    dialog: &mut RecoveryDialog,
) -> Option<RecoveryAction> {
    let theme = Theme::get(ctx);
    let mut apply = false;
    let mut cancel = false;
    let result = crate::ui::widgets::modal(ctx, Id::unique("cloud-recovery")).show(ctx, |ui| {
        ui.set_width(520.0);
        ui.heading("Sort out cloud settings");
        ui.label(RichText::new("Choose which cloud settings to keep. Nothing in rclone or in the cloud is changed, and copies of every version are kept.").color(theme.muted));
        ui.add_space(crate::theme::space::L);
        ui.radio_value(
            &mut dialog.choice,
            SnapshotChoice::Current,
            format!("Keep the current settings ({} connections)", dialog.review.current_count),
        );
        for (choice, label, summary) in [
            (SnapshotChoice::Saved, "Use the settings saved on disk", &dialog.review.saved),
            (SnapshotChoice::Recovery, "Use the recovery copy", &dialog.review.recovered),
        ] {
            match summary {
                Ok(Some(count)) => {
                    ui.radio_value(&mut dialog.choice, choice, format!("{label} ({count} connections)"));
                }
                Ok(None) => {
                    ui.add_enabled(false, egui::Label::new(format!("{label}: not found")));
                }
                Err(error) => {
                    ui.add(egui::Label::new(
                        RichText::new(format!("{label}: {error}")).color(theme.warn)
                    ).wrap());
                }
            }
        }
        if let Some(origin) = &dialog.review.origin {
            ui.add(egui::Label::new(
                RichText::new(format!("Recovery copy from: {}", origin.display())).color(theme.muted)
            ).wrap());
        }
        match dialog.review.selected_connections(dialog.choice) {
            Ok(connections) if !connections.is_empty() => {
                ui.label("Connections in this version:");
                let height = ui.text_style_height(&egui::TextStyle::Body);
                egui::ScrollArea::vertical().max_height(90.0).show_rows(
                    ui, height, connections.len(), |ui, rows| {
                        for connection in &connections[rows] {
                            ui.label(format!("{} ({})", connection.name, connection.id));
                        }
                    },
                );
            }
            Ok(_) => { ui.label("No connections in this version."); }
            Err(error) => { ui.colored_label(theme.danger, error.to_string()); }
        }
        if !dialog.review.pending.is_empty() {
            ui.separator();
            for record in &dialog.review.pending {
                ui.label(format!(
                    "Unfinished {}: {} ({})",
                    match &record.change {
                        Change::Save { previous: None, .. } => "new connection",
                        Change::Save { .. } => "change",
                        Change::Remove { .. } => "removal",
                    },
                    record.change.connection().name,
                    match record.receipt {
                        Some(cloud::Receipt::Saved) => "it finished",
                        Some(cloud::Receipt::Deleted) => "it was removed",
                        Some(cloud::Receipt::Unchanged) => "nothing changed",
                        None | Some(cloud::Receipt::Unconfirmed) => "result unknown",
                    },
                )).on_hover_text(format!(
                    "Connection ID {}. Request {}.",
                    record.change.connection().id,
                    record.request_id.as_deref().unwrap_or("from an older version")
                ));
            }
            ui.checkbox(&mut dialog.unlink, "Remove these connections from Lucis Rover");
            ui.add(egui::Label::new(
                RichText::new(
                    "Each one is taken off Lucis Rover's list, including an existing connection whose change didn't finish. rclone's own settings and your files in the cloud stay as they are; add the connection again to use it."
                ).color(theme.warn)
            ).wrap());
        }
        ui.add_space(crate::theme::space::M);
        ui.label(RichText::new("Copies of every version are kept first. Cloud drives stay disconnected until you connect them.").color(theme.muted));
        crate::ui::widgets::dialog_buttons(ui, |ui| {
            cancel = ghost_button(ui, &theme, Some(glyph::CLOSE), "Cancel", false).clicked();
            ui.add_enabled_ui(
                dialog.unlink || !dialog.review.requires_unlink(dialog.choice),
                |ui| {
                    apply = primary_button(ui, &theme, glyph::CHECK, "Keep this and continue").clicked();
                },
            );
        });
    });

    if apply {
        Some(RecoveryAction::Apply)
    } else if cancel || result.should_close() {
        Some(RecoveryAction::Cancel)
    } else {
        None
    }
}
