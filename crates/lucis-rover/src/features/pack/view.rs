//! "Compress to…": pick the archive name, format (ZIP, 7z, tar, tar.gz, tar.xz, tar.bz2), level
//! and, for 7z, a password. The work runs as a background job in `zipjob.rs`.

use egui::{Id, RichText, TextEdit};

use crate::theme::{Theme, glyph, space};
use crate::ui::widgets::{ghost_button, primary_button};
use crate::zipjob::{PackFormat, PackLevel};

pub(crate) use super::state::PackDialog;

pub(super) struct Outcome {
    pub(super) submit: bool,
    pub(super) close: bool,
}

pub(super) fn show(ctx: &egui::Context, d: &mut PackDialog) -> Outcome {
    let t = Theme::get(ctx);
    let mut go = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let mut close = false;
    let r = crate::ui::widgets::modal(ctx, Id::unique("pack-dialog")).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.heading("Compress");
        ui.label(
            RichText::new(format!(
                "{} into {}",
                crate::jobs::items(&d.sources),
                d.dir.display()
            ))
            .color(t.muted),
        );
        ui.add_space(space::L);
        ui.label("Archive name");
        ui.horizontal(|ui| {
            let name = ui.add(TextEdit::singleline(&mut d.name).desired_width(340.0));
            if std::mem::take(&mut d.focus) {
                name.request_focus();
            }
            ui.label(RichText::new(d.pack.format.ext()).color(t.muted));
        });
        ui.add_space(space::S);
        ui.label("Format");
        egui::ComboBox::from_id_salt("pack-format")
            .width(340.0)
            .selected_text(d.pack.format.label())
            .show_ui(ui, |ui| {
                for f in PackFormat::ALL {
                    ui.selectable_value(&mut d.pack.format, f, f.label());
                }
            });
        ui.add_space(space::S);
        ui.horizontal(|ui| {
            ui.label("Compression");
            let enabled = d.pack.format != PackFormat::Tar;
            ui.add_enabled_ui(enabled, |ui| {
                ui.radio_value(&mut d.pack.level, PackLevel::Fast, "Fast");
                ui.radio_value(&mut d.pack.level, PackLevel::Normal, "Normal");
                ui.radio_value(&mut d.pack.level, PackLevel::Best, "Smallest");
            });
        });
        if d.pack.format == PackFormat::SevenZ {
            ui.add_space(space::S);
            ui.label("Password (optional)");
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut d.pack.password)
                        .password(!d.show_password)
                        .desired_width(340.0),
                );
                ui.checkbox(&mut d.show_password, "Show");
            });
            if !d.pack.password.is_empty() {
                ui.label(
                    RichText::new(
                        "AES-256. File names are hidden too. There's no way to open the \
                         archive without the password.",
                    )
                    .size(t.small())
                    .color(t.muted),
                );
            }
        }
        if let Some(e) = &d.error {
            ui.add_space(space::M);
            crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, e);
        }
        crate::ui::widgets::dialog_buttons(ui, |ui| {
            if ghost_button(ui, &t, Some(glyph::CLOSE), "Cancel", false).clicked() {
                close = true;
            }
            if primary_button(ui, &t, glyph::CHECK, "Compress").clicked() {
                go = true;
            }
        });
    });
    if r.should_close() {
        close = true;
    }

    Outcome { submit: go, close }
}
