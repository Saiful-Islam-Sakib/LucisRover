use eframe::egui::{self, Color32, RichText, Ui};

/// A readable failure line; any command output or trace is folded into "Details".
pub(crate) fn error_text(ui: &mut Ui, color: Color32, text: impl AsRef<str>) {
    let message = crate::ui::message::parse(text.as_ref());
    ui.add(egui::Label::new(RichText::new(&message.summary).color(color)).wrap());
    if let Some(details) = &message.details {
        error_details(ui, details);
    }
}

pub(crate) fn error_details(ui: &mut Ui, details: &str) {
    egui::CollapsingHeader::new(RichText::new("Details").small())
        .id_salt(("error-details", details))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("error-details-scroll", details))
                .max_height(140.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(details).small().monospace())
                            .wrap()
                            .selectable(true),
                    );
                });
            if ui.small_button("Copy details").clicked() {
                ui.ctx().copy_text(details.to_owned());
            }
        });
}

/// Keep diagnostics available without letting command output dominate a narrow pane.
pub(crate) fn inline_error(ui: &mut Ui, summary: &str, detail: &str) -> bool {
    ui.push_id(summary, |ui| {
        egui::Frame::group(ui.style())
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                ui.add(
                    egui::Label::new(RichText::new(summary).color(ui.visuals().warn_fg_color))
                        .wrap(),
                );
                let message = crate::ui::message::parse(detail);
                if message.summary != summary {
                    ui.add(egui::Label::new(RichText::new(&message.summary).small().weak()).wrap());
                }
                let retry = ui.small_button("Try again").clicked();
                if let Some(details) = &message.details {
                    error_details(ui, details);
                }
                retry
            })
            .inner
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(raw: &str) -> Vec<String> {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            error_text(ui, Color32::RED, raw);
        });
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn traces_stay_collapsed_until_details_are_opened() {
        let shown = texts("Copy failed\n   at System.IO.File.Copy(String a)\nstack backtrace:");
        assert!(shown.iter().any(|text| text == "Copy failed"));
        assert!(shown.iter().any(|text| text == "Details"));
        assert!(!shown.iter().any(|text| text.contains("System.IO")));
    }

    #[test]
    fn short_errors_show_no_details_toggle() {
        let shown = texts("The disk is full.");
        assert_eq!(shown, ["The disk is full."]);
    }
}
