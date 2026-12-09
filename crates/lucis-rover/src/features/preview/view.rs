//! Spacebar quick-look window for asynchronous text, image, and folder previews.

use std::{path::PathBuf, sync::Arc};

use eframe::egui::{self, Galley, RichText, TextureHandle};

use crate::{app::App, preview::PreviewContent};

use super::state::PreviewModel;

#[derive(Default)]
pub(crate) struct PreviewState {
    state: PreviewModel,
    texture: Option<TextureHandle>,
    /// Laid-out highlighted code, built once per preview.
    code: Option<Arc<Galley>>,
}

enum Action {
    Open(PathBuf, bool),
}

impl App {
    pub(crate) fn open_quick_look(&mut self) {
        let path = self
            .pane(self.navigation.active)
            .cursor_entry()
            .map(|entry| entry.path.clone())
            .or_else(|| {
                self.pane(self.navigation.active)
                    .selected_entries()
                    .next()
                    .map(|entry| entry.path.clone())
            });
        let Some(path) = path else {
            self.notify("Select a file or folder to preview.");
            return;
        };
        self.features
            .preview
            .request(path, self.features.plugins.active.clone(), &self.ctx);
    }

    pub(crate) fn preview_window(&mut self, ctx: &egui::Context) {
        self.features
            .preview
            .poll(ctx, &self.features.plugins.active);
        if !self.features.preview.state.open {
            return;
        }
        let mut open = true;
        let mut actions = Vec::new();
        egui::Window::new("Quick Look")
            .open(&mut open)
            .default_size([760.0, 620.0])
            .resizable(true)
            .show(ctx, |ui| {
                if self.features.preview.state.loading {
                    ui.spinner();
                    ui.label("Loading preview…");
                }
                if let Some(error) = &self.features.preview.state.error {
                    ui.label(RichText::new(error).color(egui::Color32::LIGHT_RED));
                }
                if let Some(data) = &mut self.features.preview.state.data {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(data.path.display().to_string()).strong());
                        if let Some(size) = data.size {
                            ui.label(lucis_rover_core::format::format_size(size));
                        } else {
                            ui.label("Folder");
                        }
                        if ui.button("Open").clicked() {
                            actions.push(Action::Open(
                                data.path.clone(),
                                matches!(&data.content, PreviewContent::Folder(_)),
                            ));
                        }
                    });
                    if let Some(modified) = data.modified {
                        ui.label(
                            RichText::new(format!("Modified: {}", crate::ui::formatting::format_time(modified)))
                                .small()
                                .weak(),
                        );
                    }
                    if !data.props.is_empty() {
                        egui::Grid::new("quick-look-props")
                            .num_columns(2)
                            .spacing([16.0, 2.0])
                            .show(ui, |ui| {
                                for (label, value) in &data.props {
                                    ui.label(RichText::new(*label).small().weak());
                                    ui.label(RichText::new(value).small());
                                    ui.end_row();
                                }
                            });
                    }
                    ui.separator();
                    match &mut data.content {
                        PreviewContent::Text(text) => {
                            egui::ScrollArea::both().show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(text)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(ui.available_width())
                                        .interactive(false),
                                );
                            });
                        }
                        PreviewContent::Code(..) => {
                            if let Some(galley) = &self.features.preview.code {
                                egui::ScrollArea::both().show(ui, |ui| {
                                    ui.add(egui::Label::new(galley.clone()).selectable(true));
                                });
                            }
                        }
                        PreviewContent::Image(_) | PreviewContent::Thumbnail(_) => {
                            if let Some(texture) = &self.features.preview.texture {
                                let available = ui.available_size();
                                let image_size = texture.resolution_vec2();
                                let scale = (available.x / image_size.x)
                                    .min(available.y / image_size.y)
                                    .min(1.0);
                                ui.centered_and_justified(|ui| {
                                    ui.image((texture.id(), image_size * scale));
                                });
                            }
                        }
                        PreviewContent::Folder(names) => {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for name in names {
                                    ui.label(name.as_str());
                                }
                            });
                        }
                        PreviewContent::Plugin(source, out) => {
                            if !out.title.is_empty() {
                                ui.label(RichText::new(&out.title).strong());
                            }
                            if !out.table.is_empty() {
                                egui::Grid::new("plugin-preview-table")
                                    .num_columns(2)
                                    .spacing([16.0, 4.0])
                                    .show(ui, |ui| {
                                        for (k, v) in &out.table {
                                            ui.label(RichText::new(k).weak());
                                            ui.label(v.as_str());
                                            ui.end_row();
                                        }
                                    });
                                ui.add_space(6.0);
                            }
                            ui.label(RichText::new(format!("Preview by the {source} plugin")).small().weak());
                            egui::ScrollArea::both().show(ui, |ui| {
                                let mut text = out.text.as_str();
                                let edit = egui::TextEdit::multiline(&mut text)
                                    .desired_width(ui.available_width())
                                    .interactive(false);
                                ui.add(if out.mono {
                                    edit.font(egui::TextStyle::Monospace)
                                } else {
                                    edit
                                });
                            });
                        }
                        PreviewContent::Info(message) => {
                            ui.label(message.as_str());
                            ui.label(
                                RichText::new(
                                    "Preview is read-only. Open uses the file's registered Windows application.",
                                )
                                .small()
                                .weak(),
                            );
                        }
                    }
                }
            });
        if !open {
            self.features.preview.close();
        }
        for action in actions {
            match action {
                Action::Open(path, true) => self.navigate(self.navigation.active, path),
                Action::Open(path, false) => self.open_files(vec![path]),
            }
        }
    }
}

impl PreviewState {
    fn request(
        &mut self,
        path: PathBuf,
        plugins: crate::services::plugins::Snapshot,
        ctx: &egui::Context,
    ) {
        self.texture = None;
        self.code = None;
        self.state.request(
            path,
            crate::theme::Theme::get(ctx).dark,
            plugins,
            &crate::ui::repaint::wake(ctx),
        );
    }

    fn poll(&mut self, ctx: &egui::Context, plugins: &crate::services::plugins::Snapshot) {
        if self.state.open
            && self.state.refresh_plugins(
                plugins,
                crate::theme::Theme::get(ctx).dark,
                &crate::ui::repaint::wake(ctx),
            )
        {
            self.texture = None;
            self.code = None;
        }
        let Some(id) = self.state.poll() else {
            return;
        };
        self.texture = match self.state.data.as_ref().map(|d| &d.content) {
            Some(PreviewContent::Image(image) | PreviewContent::Thumbnail(image)) => {
                let size = [image.width() as usize, image.height() as usize];
                Some(ctx.load_texture(
                    format!("quick-look-{id}"),
                    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                    egui::TextureOptions::LINEAR,
                ))
            }
            _ => None,
        };
        self.code = match self.state.data.as_ref().map(|d| &d.content) {
            Some(PreviewContent::Code(text, spans)) => {
                let font = egui::TextStyle::Monospace.resolve(&ctx.global_style());
                let plain = crate::theme::Theme::get(ctx).text;
                let job = crate::highlight::job(text, spans, font, plain);
                Some(ctx.fonts_mut(|f| f.layout_job(job)))
            }
            _ => None,
        };
    }

    fn close(&mut self) {
        self.state.close();
        self.texture = None;
        self.code = None;
    }
}
