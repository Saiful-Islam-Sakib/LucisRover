//! "Compress to…": pick the archive name, format (ZIP, 7z, tar, tar.gz, tar.xz, tar.bz2), level
//! and, for 7z, a password. The work runs as a background job in `zipjob.rs`.

use std::path::PathBuf;

use egui::{Id, Modal, RichText, TextEdit};
use lucis_rover_ops::names::invalid_name_reason;

use crate::app::App;
use crate::jobs::What;
use crate::theme::{Theme, glyph};
use crate::ui::widgets::{ghost_button, primary_button};
use crate::zipjob::{Pack, PackFormat, PackLevel, pack_name};

pub(crate) struct PackDialog {
    sources: Vec<PathBuf>,
    dir: PathBuf,
    name: String,
    pack: Pack,
    show_password: bool,
    error: Option<String>,
    focus: bool,
}

/// Splits a typed extension off the name: "backup.tar.gz" gives ("backup", tar.gz).
fn split_format(name: &str) -> (&str, Option<PackFormat>) {
    match PackFormat::of_name(name) {
        Some(f) => (&name[..name.len() - f.ext().len()], Some(f)),
        None => (name, None),
    }
}

impl App {
    pub(crate) fn compress_as(&mut self, s: usize) {
        let sources = self.selected_paths(s);
        let Some((dir, name)) = pack_name(&sources) else {
            self.notify("Select the files or folders to compress.");
            return;
        };
        self.pack = Some(PackDialog {
            sources,
            dir,
            name,
            pack: Pack {
                format: self.settings.pack_format,
                level: self.settings.pack_level,
                password: String::new(),
            },
            show_password: false,
            error: None,
            focus: true,
        });
    }

    pub(crate) fn pack_dialog(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(d) = &mut self.pack else { return };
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
            let typed = d.name.trim().to_owned();
            let (stem, typed_format) = split_format(&typed);
            let stem = stem.trim_end().to_owned();
            if let Some(f) = typed_format {
                d.pack.format = f;
            }
            let file = format!("{stem}{}", d.pack.format.ext());
            let dest = d.dir.join(&file);
            d.error = invalid_name_reason(&stem).map(str::to_owned).or_else(|| {
                std::fs::symlink_metadata(&dest)
                    .is_ok()
                    .then(|| format!("\"{file}\" already exists here."))
            });
            if d.error.is_none() {
                let Some(d) = self.pack.take() else { return };
                self.settings.pack_format = d.pack.format;
                self.settings.pack_level = d.pack.level;
                self.spawn_zip(What::Compress {
                    sources: d.sources,
                    dest,
                    pack: d.pack,
                });
                return;
            }
        }
        if close {
            self.pack = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_extensions_pick_the_format() {
        assert_eq!(
            split_format("backup.tar.gz"),
            ("backup", Some(PackFormat::TarGz))
        );
        assert_eq!(split_format("a.TAR"), ("a", Some(PackFormat::Tar)));
        assert_eq!(split_format("x.7z"), ("x", Some(PackFormat::SevenZ)));
        assert_eq!(split_format("report v2"), ("report v2", None));
        let _ = pack_name;
    }
}
