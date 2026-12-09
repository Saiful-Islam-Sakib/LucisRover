//! "Compress to…": pick the archive name, format (ZIP, 7z, tar, tar.gz, tar.xz, tar.bz2), level
//! and, for 7z, a password. The work runs as a background job in `zipjob.rs`.

use egui::{Id, Modal, RichText, TextEdit};

use crate::app::App;
use crate::jobs::What;
use crate::theme::{Theme, glyph};
use crate::ui::widgets::{ghost_button, primary_button};
use crate::zipjob::{Pack, PackFormat, PackLevel, pack_name};

pub(crate) use super::state::PackDialog;

impl App {
    pub(crate) fn compress_as(&mut self, s: usize) {
        let sources = self.selected_paths(s);
        let Some((dir, name)) = pack_name(&sources) else {
            self.notify("Select the files or folders to compress.");
            return;
        };
        let Ok(name) = name.into_string() else {
            self.notify(
                "The selected native filename cannot be represented in an archive. Rename it first.",
            );
            return;
        };
        self.features.pack = Some(PackDialog {
            sources,
            dir,
            name,
            pack: Pack {
                format: self.preferences.settings.pack_format,
                level: self.preferences.settings.pack_level,
                password: String::new(),
            },
            show_password: false,
            error: None,
            focus: true,
        });
    }

    pub(crate) fn pack_dialog(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(d) = &mut self.features.pack else {
            return;
        };
        let mut go = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let mut close = false;
        let r = Modal::new(Id::unique("pack-dialog")).show(ctx, |ui| {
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
            ui.add_space(10.0);
            ui.label("Archive name");
            ui.horizontal(|ui| {
                let name = ui.add(TextEdit::singleline(&mut d.name).desired_width(340.0));
                if std::mem::take(&mut d.focus) {
                    name.request_focus();
                }
                ui.label(RichText::new(d.pack.format.ext()).color(t.muted));
            });
            ui.add_space(6.0);
            ui.label("Format");
            egui::ComboBox::from_id_salt("pack-format")
                .width(340.0)
                .selected_text(d.pack.format.label())
                .show_ui(ui, |ui| {
                    for f in PackFormat::ALL {
                        ui.selectable_value(&mut d.pack.format, f, f.label());
                    }
                });
            ui.add_space(6.0);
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
                ui.add_space(6.0);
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
                ui.add_space(4.0);
                ui.label(RichText::new(e).color(t.danger));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if primary_button(ui, &t, glyph::CHECK, "Compress").clicked() {
                    go = true;
                }
                if ghost_button(ui, &t, None, "Cancel", false).clicked() {
                    close = true;
                }
            });
        });
        if r.should_close() {
            close = true;
        }
        if go {
            let destination = d.destination();
            d.error = destination.as_ref().err().cloned();
            if let Ok(dest) = destination {
                let Some(d) = self.features.pack.take() else {
                    return;
                };
                self.preferences.settings.pack_format = d.pack.format;
                self.preferences.settings.pack_level = d.pack.level;
                self.spawn_zip(What::Compress {
                    sources: d.sources,
                    dest,
                    pack: d.pack,
                });
                return;
            }
        }
        if close {
            self.features.pack = None;
        }
    }
}
