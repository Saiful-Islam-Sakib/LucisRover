use super::*;
use crate::cloud::SnapshotChoice;

impl App {
    pub(super) fn cloud_recovery_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.features.cloud.recovery_dialog else {
            return;
        };
        let theme = Theme::get(ctx);
        let mut apply = false;
        let mut cancel = false;
        let result = Modal::new(Id::unique("cloud-recovery")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.heading("Review retained cloud snapshots");
            ui.label("The backend is not changed. No credentials, account identity or prior unknown command completion can be inferred from these files.");
            ui.add_space(8.0);
            ui.radio_value(
                &mut dialog.choice,
                SnapshotChoice::Current,
                format!("Keep current accepted snapshot ({} connections)", dialog.review.current_count),
            );
            for (choice, label, summary) in [
                (SnapshotChoice::Saved, "Use on-disk settings", &dialog.review.saved),
                (SnapshotChoice::Recovery, "Use recovery copy", &dialog.review.recovered),
            ] {
                match summary {
                    Ok(Some(count)) => {
                        ui.radio_value(&mut dialog.choice, choice, format!("{label} ({count} connections)"));
                    }
                    Ok(None) => {
                        ui.add_enabled(false, egui::Label::new(format!("{label}: missing")));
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
                    RichText::new(format!("Recovery source: {}", origin.display())).color(theme.muted)
                ).wrap());
            }
            match dialog.review.selected_connections(dialog.choice) {
                Ok(connections) if !connections.is_empty() => {
                    ui.label("Selected connections:");
                    let height = ui.text_style_height(&egui::TextStyle::Body);
                    egui::ScrollArea::vertical().max_height(90.0).show_rows(
                        ui, height, connections.len(), |ui, rows| {
                            for connection in &connections[rows] {
                                ui.label(format!("{} ({})", connection.name, connection.id));
                            }
                        },
                    );
                }
                Ok(_) => { ui.label("No managed connections in this snapshot."); }
                Err(error) => { ui.colored_label(theme.danger, error.to_string()); }
            }
            if !dialog.review.pending.is_empty() {
                ui.separator();
                for record in &dialog.review.pending {
                    ui.label(format!(
                        "Unresolved {}: {} [{}] ({})",
                        match record.change {
                            Change::Save { .. } => "save",
                            Change::Remove { .. } => "removal",
                        },
                        record.change.connection().name,
                        record.change.connection().id,
                        match record.receipt {
                            Some(cloud::Receipt::Saved) => "saved",
                            Some(cloud::Receipt::Deleted) => "deleted",
                            Some(cloud::Receipt::Unchanged) => "unchanged",
                            None | Some(cloud::Receipt::Unconfirmed) => "outcome unconfirmed",
                        },
                    )).on_hover_text(record.request_id.as_deref().unwrap_or("Legacy request: identity unavailable"));
                }
                ui.checkbox(&mut dialog.unlink, "Remove unresolved shortcuts; keep their backend data untouched");
                ui.add(egui::Label::new(
                    RichText::new(
                        "Discarding any unresolved request requires this unlink. Unknown receipts stay unknown in the retained records; nothing is signed in, deleted or replayed."
                    ).color(theme.warn)
                ).wrap());
            }
            ui.add_space(8.0);
            ui.label("All input files and the current accepted state are preserved under unique archive names before the selected settings are published without replacement. Automatic connections stay paused or off.");
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_enabled_ui(
                    dialog.unlink || !dialog.review.requires_unlink(dialog.choice),
                    |ui| {
                        apply = primary_button(ui, &theme, glyph::CHECK, "Preserve and apply offline").clicked();
                    },
                );
                cancel = ghost_button(ui, &theme, None, "Cancel", false).clicked();
            });
        });
        if apply {
            match self.cloud_change_admission().and_then(|()| {
                self.features
                    .cloud
                    .resolve_recovery(&crate::ui::repaint::wake(&self.ctx))
            }) {
                Ok(()) => {}
                Err(error) => self.notify(error),
            }
        } else if cancel || result.should_close() {
            self.features.cloud.recovery_dialog = None;
        }
    }
}
