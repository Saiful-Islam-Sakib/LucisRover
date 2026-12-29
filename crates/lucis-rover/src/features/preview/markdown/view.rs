use std::{collections::HashMap, path::Path};

use egui::{Color32, FontId, RichText, TextFormat, TextureHandle};

use super::state::{Session, Slot};
use crate::services::preview::markdown::{
    Kind, Node,
    images::{self, Address},
};

#[derive(Default)]
pub(in crate::features::preview) struct View {
    textures: HashMap<String, TextureHandle>,
    anchor: Option<String>,
}

enum Intent {
    Go(String),
    Load(String),
}

impl View {
    pub(in crate::features::preview) fn show(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut Session,
        path: &Path,
        actions: &mut Vec<super::super::view::Action>,
    ) {
        ui.horizontal_wrapped(|ui| {
            let rendered = ui.selectable_value(&mut session.source, false, "Rendered");
            let source = ui.selectable_value(&mut session.source, true, "Source");
            if rendered.changed() || source.changed() {
                ui.ctx().request_repaint();
            }
            if !session.source && session.can_render_html() && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::GLOBE, "Render HTML")).clicked() {
                session.render_html();
                ui.ctx().request_repaint();
            }
            if !session.source && session.can_approve_all()
                && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::PICTURE, "Load all images"))
                    .on_hover_text("Allow this preview's images to contact their remote hosts or follow linked paths.")
                    .clicked()
            {
                session.approve(None);
                ui.ctx().request_repaint();
            }
        });
        if session.source {
            return;
        }
        for (src, pixels) in session.take_decoded() {
            let size = [pixels.width() as usize, pixels.height() as usize];
            self.textures.insert(
                src.to_owned(),
                ui.ctx().load_texture(
                    format!("markdown-{src}"),
                    egui::ColorImage::from_rgba_unmultiplied(size, pixels.as_raw()),
                    egui::TextureOptions::LINEAR,
                ),
            );
        }
        let doc = match session.document() {
            Ok(doc) => doc,
            Err(error) => {
                ui.label(error);
                return;
            }
        };
        let old_anchor = self.anchor.take();
        let mut render = Render {
            session,
            textures: &self.textures,
            anchor: old_anchor.as_deref(),
            found_anchor: false,
            intents: Vec::new(),
        };
        egui::ScrollArea::vertical()
            .id_salt(path)
            .show(ui, |ui| render.blocks(ui, &doc.nodes));
        if old_anchor.is_some() && !render.found_anchor {
            actions.push(super::super::view::Action::Report(
                "Heading not visible in this preview.".into(),
            ));
        }
        for intent in render.intents {
            match intent {
                Intent::Load(src) => {
                    session.approve(Some(src));
                    ui.ctx().request_repaint();
                }
                Intent::Go(target) => {
                    use super::super::view::Action;
                    match images::address(path, &target) {
                        Ok(Address::Web(url)) => actions.push(Action::Web(url)),
                        Ok(Address::File(path)) => actions.push(Action::Open(path, false)),
                        Ok(Address::Anchor(anchor)) => {
                            self.anchor = Some(anchor);
                            ui.ctx().request_repaint();
                        }
                        Err(error) => actions.push(Action::Report(error)),
                    }
                }
            }
        }
    }
}

struct Render<'a> {
    session: &'a Session,
    textures: &'a HashMap<String, TextureHandle>,
    anchor: Option<&'a str>,
    found_anchor: bool,
    intents: Vec<Intent>,
}

impl Render<'_> {
    fn blocks(&mut self, ui: &mut egui::Ui, nodes: &[Node]) {
        let mut start = 0;
        for (i, node) in nodes.iter().enumerate() {
            let Node::Element { kind, children } = node else {
                continue;
            };
            if !matches!(
                kind,
                Kind::Paragraph
                    | Kind::Heading { .. }
                    | Kind::Pre
                    | Kind::Quote
                    | Kind::List(_)
                    | Kind::Rule
                    | Kind::Table
                    | Kind::Details
                    | Kind::Group
            ) {
                continue;
            }
            if start != i {
                self.line(ui, &nodes[start..i], None);
            }
            start = i + 1;
            ui.push_id(i, |ui| match kind {
                Kind::Heading { level, anchor } => {
                    let size = 25.0 - 2.0 * f32::from(*level);
                    let response = ui.scope(|ui| self.line(ui, children, Some(size))).response;
                    if self.anchor == Some(anchor) {
                        self.found_anchor = true;
                        response.scroll_to_me(Some(egui::Align::Min));
                    }
                }
                Kind::Pre => {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(text(children)).monospace())
                                .selectable(true),
                        );
                    });
                }
                Kind::Quote => {
                    egui::Frame::group(ui.style()).show(ui, |ui| self.blocks(ui, children));
                }
                Kind::List(first) => {
                    let mut n = *first;
                    for (i, child) in children.iter().enumerate() {
                        if let Node::Element {
                            kind: Kind::Item,
                            children,
                        } = child
                        {
                            ui.push_id(i, |ui| {
                                ui.horizontal_top(|ui| {
                                    ui.label(
                                        n.map_or_else(|| "\u{2022}".into(), |n| format!("{n}.")),
                                    );
                                    ui.vertical(|ui| self.blocks(ui, children));
                                });
                            });
                            n = n.map(|n| n.saturating_add(1));
                        }
                    }
                }
                Kind::Rule => {
                    ui.separator();
                }
                Kind::Table => {
                    egui::ScrollArea::horizontal().show(ui, |ui| {
                        egui::Grid::new("table")
                            .min_col_width(110.0)
                            .max_col_width(300.0)
                            .spacing([12.0, 4.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for (i, row) in rows(children).into_iter().enumerate() {
                                    for (j, cell) in row.iter().enumerate() {
                                        if let Node::Element {
                                            kind: Kind::Cell(header),
                                            children,
                                        } = cell
                                        {
                                            ui.push_id((i, j), |ui| {
                                                self.line(
                                                    ui,
                                                    children,
                                                    header.then(|| {
                                                        egui::TextStyle::Body
                                                            .resolve(ui.style())
                                                            .size
                                                    }),
                                                );
                                            });
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                }
                Kind::Details => {
                    let summary = children.iter().find(|node| {
                        matches!(
                            node,
                            Node::Element {
                                kind: Kind::Summary,
                                ..
                            }
                        )
                    });
                    let title = summary
                        .map_or_else(|| "Details".into(), |node| text(std::slice::from_ref(node)));
                    egui::CollapsingHeader::new(title).show(ui, |ui| {
                        self.blocks(ui, children);
                    });
                }
                Kind::Group => self.blocks(ui, children),
                _ => self.line(ui, children, None),
            });
        }
        if start < nodes.len() {
            self.line(ui, &nodes[start..], None);
        }
    }

    fn line(&mut self, ui: &mut egui::Ui, nodes: &[Node], heading: Option<f32>) {
        if nodes
            .iter()
            .all(|n| matches!(n, Node::Text(s) if s.trim().is_empty()))
        {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let mut job = egui::text::LayoutJob::default();
            let style = Inline {
                strong: heading.is_some(),
                heading,
                ..Inline::default()
            };
            self.inline(ui, nodes, style, &mut job);
            flush(ui, &mut job);
        });
    }

    fn inline(
        &mut self,
        ui: &mut egui::Ui,
        nodes: &[Node],
        style: Inline,
        job: &mut egui::text::LayoutJob,
    ) {
        for node in nodes {
            match node {
                Node::Text(s) => {
                    let s = s.replace('\n', " ");
                    job.append(&s, 0.0, style.format(ui));
                }
                Node::Image { src, alt } => {
                    flush(ui, job);
                    if let Some(texture) = self.textures.get(src) {
                        let size = texture.resolution_vec2();
                        let fit = (ui.available_width() / size.x).min(260.0 / size.y).min(1.0);
                        ui.image((texture.id(), size * fit)).on_hover_text(alt);
                    } else {
                        match self.session.slot(src) {
                            Some(Slot::AwaitingApproval) => {
                                if ui
                                    .add(crate::ui::widgets::icon_text(
                                        crate::theme::glyph::PICTURE,
                                        &format!("Load image: {alt}"),
                                    ))
                                    .on_hover_text(src)
                                    .clicked()
                                {
                                    self.intents.push(Intent::Load(src.clone()));
                                }
                            }
                            Some(Slot::Error(error)) => {
                                ui.label(format!("[{alt}: {error}]"));
                            }
                            _ => {
                                ui.label(format!("[{alt}: loading image]"));
                            }
                        }
                    }
                }
                Node::Element { kind, children } => {
                    let mut next = style;
                    match kind {
                        Kind::Strong => next.strong = true,
                        Kind::Emphasis => next.italic = true,
                        Kind::Strike => next.strike = true,
                        Kind::Code => next.code = true,
                        Kind::Break => {
                            job.append("\n", 0.0, style.format(ui));
                            continue;
                        }
                        Kind::Checkbox(checked) => {
                            flush(ui, job);
                            let mut checked = *checked;
                            ui.add_enabled(false, egui::Checkbox::new(&mut checked, ""));
                            continue;
                        }
                        Kind::Summary => continue,
                        Kind::Link(target) => {
                            flush(ui, job);
                            // Images in links still obey the image policy; only the link label
                            // can open a destination.
                            if ui.link(text(children)).on_hover_text(target).clicked() {
                                self.intents.push(Intent::Go(target.clone()));
                            }
                            if children
                                .iter()
                                .any(|node| matches!(node, Node::Image { .. }))
                            {
                                self.inline(ui, children, style, job);
                            }
                            continue;
                        }
                        _ => {}
                    }
                    self.inline(ui, children, next, job);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Inline {
    heading: Option<f32>,
    strong: bool,
    italic: bool,
    strike: bool,
    code: bool,
}

impl Inline {
    fn format(self, ui: &egui::Ui) -> TextFormat {
        let mut font_id = if self.code {
            egui::TextStyle::Monospace.resolve(ui.style())
        } else {
            egui::TextStyle::Body.resolve(ui.style())
        };
        if self.strong && !self.code {
            font_id.family = crate::ui::fonts::semibold();
        }
        if let Some(size) = self.heading {
            font_id = FontId::new(size, font_id.family);
        }
        let color = if self.strong {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().text_color()
        };
        TextFormat {
            font_id,
            color,
            italics: self.italic,
            strikethrough: egui::Stroke::new(if self.strike { 1.0 } else { 0.0 }, color),
            background: if self.code {
                ui.visuals().faint_bg_color
            } else {
                Color32::TRANSPARENT
            },
            ..Default::default()
        }
    }
}

fn flush(ui: &mut egui::Ui, job: &mut egui::text::LayoutJob) {
    if !job.text.is_empty() {
        ui.add(
            egui::Label::new(std::mem::take(job))
                .wrap()
                .selectable(true),
        );
    }
}

fn rows(nodes: &[Node]) -> Vec<&[Node]> {
    let mut result = Vec::new();
    for node in nodes {
        if let Node::Element { kind, children } = node {
            match kind {
                Kind::Row => result.push(children.as_slice()),
                Kind::Group => result.extend(rows(children)),
                _ => {}
            }
        }
    }
    result
}

fn text(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(s) => out.push_str(s),
            Node::Image { alt, .. } => out.push_str(alt),
            Node::Element {
                kind: Kind::Break, ..
            } => out.push('\n'),
            Node::Element { children, .. } => out.push_str(&text(children)),
        }
    }
    out
}
