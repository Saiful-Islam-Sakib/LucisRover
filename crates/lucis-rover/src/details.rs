//! The right-hand details pane: metadata and a small preview of the focused item.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, FontId, Layout, RichText, ScrollArea, TextureHandle, Ui, Vec2};
use lucis_rover_core::format::{format_size, format_time};

use crate::{
    app::{App, Msg},
    fonts,
    preview::{PreviewContent, PreviewData},
    theme::{self, Theme, glyph},
};

#[derive(Default)]
pub(crate) struct DetailsState {
    path: Option<PathBuf>,
    data: Option<Result<PreviewData, String>>,
    texture: Option<TextureHandle>,
}

impl App {
    pub(crate) fn details_loaded(&mut self, path: PathBuf, result: Result<PreviewData, String>) {
        if self.details.path.as_deref() == Some(path.as_path()) {
            self.details.texture = None;
            self.details.data = Some(result);
        }
    }

    fn request_details(&mut self, path: Option<PathBuf>) {
        if self.details.path == path {
            return;
        }
        self.details = DetailsState {
            path: path.clone(),
            ..Default::default()
        };
        if let Some(path) = path {
            let tx = self.tx.clone();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                let result = crate::preview::load(path.clone());
                let _ = tx.send(Msg::DetailsLoaded(path, result));
                ctx.request_repaint();
            });
        }
    }

    pub(crate) fn details_pane(&mut self, ui: &mut Ui, s: usize) {
        let t = Theme::get(ui.ctx());
        let pane = self.pane(s);
        let (count, bytes) = pane.selection_summary();
        let focused = pane
            .cursor_pos()
            .filter(|&p| count == 0 || pane.is_selected(p))
            .map(|p| pane.entry(p).clone());
        let target = if count > 1 {
            None
        } else {
            focused.as_ref().map(|e| e.path.clone()).or_else(|| {
                pane.current()
                    .filter(|p| !lucis_rover_core::path::is_page(p))
                    .map(Path::to_path_buf)
            })
        };
        self.request_details(target.clone());

        let inner = ui.max_rect().shrink2(Vec2::new(18.0, 16.0));
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
        );
        if count > 1 {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(glyph::SELECT_ALL.to_string())
                        .font(theme::icon_font(40.0))
                        .color(t.muted),
                );
                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!("{count} items selected"))
                        .font(FontId::new(15.0, fonts::semibold()))
                        .color(t.text),
                );
                if bytes > 0 {
                    ui.label(RichText::new(format_size(bytes)).color(t.muted));
                }
            });
            return;
        }
        let Some(path) = target else {
            return;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| lucis_rover_core::path::display_path(&path));

        // Preview area.
        let preview_h = 170.0;
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(inner.width(), preview_h), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, t.card_radius(), t.card_fill());
        let ctx = ui.ctx().clone();
        let mut drew = false;
        if let Some(Ok(data)) = &self.details.data {
            match &data.content {
                PreviewContent::Image(img) | PreviewContent::Thumbnail(img) => {
                    let tex = self.details.texture.get_or_insert_with(|| {
                        let size = [img.width() as usize, img.height() as usize];
                        let ci = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                        ctx.load_texture("details-preview", ci, egui::TextureOptions::LINEAR)
                    });
                    let sz = tex.resolution_vec2();
                    let scale = ((rect.width() - 16.0) / sz.x)
                        .min((rect.height() - 16.0) / sz.y)
                        .min(1.0);
                    let r = egui::Rect::from_center_size(rect.center(), sz * scale);
                    ui.painter().image(
                        tex.id(),
                        r,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    drew = true;
                }
                PreviewContent::Text(text)
                | PreviewContent::Code(text, _)
                | PreviewContent::Plugin(_, lucis_rover_plugins::PreviewOut { text, .. })
                    if !text.is_empty() =>
                {
                    let snippet: String = text.lines().take(10).collect::<Vec<_>>().join("\n");
                    let g = theme::galley(
                        &ui,
                        &snippet,
                        FontId::monospace(10.5),
                        t.muted,
                        rect.width() - 20.0,
                    );
                    let clip = rect.shrink(10.0);
                    ui.painter()
                        .with_clip_rect(clip)
                        .galley(clip.min, g, t.muted);
                    drew = true;
                }
                _ => {}
            }
        }
        if !drew {
            let icon = rect.shrink2(Vec2::new(
                rect.width() / 2.0 - 34.0,
                rect.height() / 2.0 - 30.0,
            ));
            if path.is_dir() {
                theme::paint_folder(&ui, icon, &t);
            } else {
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_uppercase())
                    .unwrap_or_default();
                theme::paint_file_badge(&ui, icon, &ext, &t);
            }
        }
        ui.add_space(14.0);
        ui.add(
            egui::Label::new(
                RichText::new(&name)
                    .font(FontId::new(15.0, fonts::semibold()))
                    .color(t.text),
            )
            .wrap(),
        );
        ui.add_space(10.0);

        let mut rows: Vec<(&str, String)> = Vec::new();
        match &self.details.data {
            Some(Ok(d)) => {
                let kind = if path.is_dir() {
                    "File folder".to_owned()
                } else {
                    path.extension()
                        .map(|e| format!("{} file", e.to_string_lossy().to_uppercase()))
                        .unwrap_or_else(|| "File".to_owned())
                };
                rows.push(("Type", kind));
                if let Some(sz) = d.size {
                    rows.push((
                        "Size",
                        format!("{} ({} bytes)", format_size(sz), group_digits(sz)),
                    ));
                }
                if let Some(m) = d.modified {
                    rows.push(("Modified", format_time(m)));
                }
                if let Some(c) = lucis_rover_ops::osfs::metadata(&path)
                    .ok()
                    .and_then(|m| m.created().ok())
                {
                    rows.push(("Created", format_time(c)));
                }
                match &d.content {
                    PreviewContent::Folder(items) => {
                        rows.push(("Contains", format!("{} items", items.len())))
                    }
                    PreviewContent::Image(img) => {
                        rows.push(("Dimensions", format!("{} × {}", img.width(), img.height())))
                    }
                    PreviewContent::Info(i) => rows.push(("Note", i.clone())),
                    PreviewContent::Thumbnail(_) => {}
                    PreviewContent::Text(_) | PreviewContent::Code(..) => {}
                    PreviewContent::Plugin(source, out) => {
                        for (k, v) in &out.table {
                            rows.push((k.as_str(), v.clone()));
                        }
                        rows.push(("Preview by", source.clone()));
                    }
                }
                for (label, value) in &d.props {
                    if !rows.iter().any(|(l, _)| l == label) {
                        rows.push((label, value.clone()));
                    }
                }
            }
            Some(Err(e)) => rows.push(("Error", e.clone())),
            None => {
                ui.add(egui::Spinner::new().size(14.0).color(t.muted));
            }
        }
        if let Some(parent) = path.parent() {
            rows.push(("Location", lucis_rover_core::path::display_path(parent)));
        }
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut ui, |ui| {
                for (k, v) in rows {
                    ui.label(RichText::new(k).size(t.small()).color(t.faint));
                    ui.add(
                        egui::Label::new(RichText::new(v).size(t.small() + 1.0).color(t.text))
                            .wrap(),
                    );
                    ui.add_space(6.0);
                }
            });
    }
}

fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
