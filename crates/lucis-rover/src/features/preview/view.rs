//! Spacebar quick-look window for asynchronous text, image, and folder previews.

use std::{path::PathBuf, sync::Arc};

use eframe::egui::{self, Galley, RichText, TextureHandle};

use crate::preview::PreviewContent;

use super::state::PreviewModel;

#[derive(Default)]
pub(crate) struct PreviewState {
    state: PreviewModel,
    texture: Option<TextureHandle>,
    /// Laid-out highlighted code, built once per preview.
    code: Option<Arc<Galley>>,
    markdown: super::markdown::view::View,
}

pub(super) enum Action {
    Open(PathBuf, bool),
    Web(url::Url),
    Report(String),
    TableLayout(PathBuf, crate::settings::TableLayout),
}

pub(super) fn show(
    ctx: &egui::Context,
    preview: &mut PreviewState,
    plugins: &crate::services::plugins::Snapshot,
    layouts: &[(PathBuf, crate::settings::TableLayout)],
) -> Vec<Action> {
    preview.poll(ctx, plugins);
    if !preview.state.open {
        return Vec::new();
    }
    let mut actions = Vec::new();
    let open = crate::ui::widgets::tool_window(
        ctx,
        "quick-look",
        "Quick Look",
        [760.0, 620.0],
        [420.0, 300.0],
        None,
        |ui| {
            if preview.state.loading {
                ui.spinner();
                ui.label("Loading preview…");
            }
            if let Some(error) = &preview.state.error {
                crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
            }
            if let Some(data) = &mut preview.state.data {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(data.path.display().to_string()).strong());
                    if let Some(size) = data.size {
                        ui.label(lucis_rover_core::format::format_size(size));
                    } else {
                        ui.label("Folder");
                    }
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::OPEN,
                            "Open",
                        ))
                        .clicked()
                    {
                        actions.push(Action::Open(
                            data.path.clone(),
                            matches!(&data.content, PreviewContent::Folder(_)),
                        ));
                    }
                });
                if let Some(modified) = data.modified {
                    ui.label(
                        RichText::new(format!(
                            "Modified: {}",
                            crate::ui::formatting::format_time(modified)
                        ))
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
                if let Some(table) = &mut preview.state.table {
                    let remembered = layouts
                        .iter()
                        .find(|(p, _)| *p == data.path)
                        .map(|(_, l)| l);
                    if let Some(layout) = super::table::view::show(ui, table, remembered) {
                        actions.push(Action::TableLayout(data.path.clone(), layout));
                    }
                    return;
                }
                if let Some(markdown) = &mut preview.state.markdown {
                    preview
                        .markdown
                        .show(ui, markdown, &data.path, &mut actions);
                    if !markdown.is_source() {
                        return;
                    }
                }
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
                        if let Some(galley) = &preview.code {
                            egui::ScrollArea::both().show(ui, |ui| {
                                ui.add(egui::Label::new(galley.clone()).selectable(true));
                            });
                        }
                    }
                    PreviewContent::Image(_) | PreviewContent::Thumbnail(_) => {
                        if let Some(texture) = &preview.texture {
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
                        ui.label(
                            RichText::new(format!("Preview by the {source} plugin"))
                                .small()
                                .weak(),
                        );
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
        },
    );
    if !open {
        preview.close();
    }

    actions
}

impl PreviewState {
    pub(super) fn request(
        &mut self,
        path: PathBuf,
        plugins: crate::services::plugins::Snapshot,
        ctx: &egui::Context,
    ) {
        self.texture = None;
        self.code = None;
        self.markdown = Default::default();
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
            self.markdown = Default::default();
        }
        let generation = self.state.poll();
        if let (Some(markdown), Some(data)) = (&mut self.state.markdown, &self.state.data) {
            markdown.poll(&data.path, &crate::ui::repaint::wake(ctx));
        }
        let Some(id) = generation else {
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
        self.markdown = Default::default();
    }

    pub(crate) fn rendered_markdown_ready(&self) -> bool {
        self.state
            .markdown
            .as_ref()
            .is_some_and(|session| session.rendered())
    }

    pub(crate) fn table_ready(&self) -> bool {
        self.state.table.is_some()
    }

    pub(crate) fn loading(&self) -> bool {
        self.state.loading
            || self.state.table.as_ref().is_some_and(|table| table.busy())
            || self
                .state
                .markdown
                .as_ref()
                .is_some_and(|session| session.loading_image())
    }
}
