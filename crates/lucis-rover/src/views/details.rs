//! The right-hand details pane: metadata and a small preview of the focused item.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, FontId, Layout, RichText, ScrollArea, TextureHandle, Ui, Vec2};
use lucis_rover_core::format::{format_size, format_time};

use crate::{
    app::App,
    fonts,
    preview::PreviewContent,
    services::{details::Details, listing_changes::PaneListing},
    theme::{self, Theme, glyph},
    ui::repaint::wake,
};

#[derive(Default)]
pub(crate) struct DetailsState {
    model: Details,
    texture: Option<TextureHandle>,
    seen: bool,
}

impl DetailsState {
    pub(crate) fn observe<'a>(&mut self, panes: impl IntoIterator<Item = &'a PaneListing>) {
        self.model.observe(panes);
    }
}

impl App {
    pub(crate) fn begin_details_frame(&mut self) {
        let mut notices = Vec::new();
        for details in &mut self.services.details {
            details.seen = false;
            notices.extend(details.model.poll());
        }
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
    }

    pub(crate) fn end_details_frame(&mut self) {
        for details in &mut self.services.details {
            if !details.seen {
                details.model.suspend();
            }
        }
    }

    fn request_details(&mut self, side: usize, path: Option<PathBuf>) {
        let details = &mut self.services.details[side];
        details.seen = true;
        if details
            .model
            .request(path, self.features.plugins.active.clone(), &wake(&self.ctx))
        {
            details.texture = None;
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
        let focused_is_dir = focused.as_ref().is_none_or(|entry| entry.is_dir);
        let target = if count > 1 {
            None
        } else {
            focused.as_ref().map(|e| e.path.clone()).or_else(|| {
                pane.current()
                    .filter(|p| !lucis_rover_core::path::is_page(p))
                    .map(Path::to_path_buf)
            })
        };
        self.request_details(s, target.clone());
        let details = &mut self.services.details[s];
        let is_dir = details
            .model
            .data()
            .and_then(|data| data.as_ref().ok())
            .and_then(|data| data.metadata.as_ref().ok())
            .map_or(focused_is_dir, |metadata| metadata.is_dir());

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
        if let Some(Ok(snapshot)) = details.model.data() {
            let data = &snapshot.preview;
            match &data.content {
                PreviewContent::Image(img) | PreviewContent::Thumbnail(img) => {
                    let tex = details.texture.get_or_insert_with(|| {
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
                    // One row per line: a single-line layout drew the line breaks as boxes.
                    let clip = rect.shrink(10.0);
                    let painter = ui.painter().with_clip_rect(clip);
                    let mut at = clip.min;
                    for line in text.lines().take(10) {
                        let g = theme::galley(
                            &ui,
                            line,
                            FontId::monospace(10.5),
                            t.muted,
                            rect.width() - 20.0,
                        );
                        let height = g.size().y;
                        painter.galley(at, g, t.muted);
                        at.y += height;
                    }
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
            if is_dir {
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
        match details.model.data() {
            Some(Ok(snapshot)) => {
                let d = &snapshot.preview;
                let kind = if is_dir {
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
                match &snapshot.metadata {
                    Ok(metadata) => {
                        if let Ok(created) = metadata.created() {
                            rows.push(("Created", format_time(created)));
                        }
                    }
                    Err(error) => rows.push(("Metadata error", error.clone())),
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
                crate::ui::widgets::busy_ring(&mut ui, 14.0);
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
