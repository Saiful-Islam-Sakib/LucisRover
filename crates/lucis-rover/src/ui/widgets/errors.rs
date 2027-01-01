use crate::theme::{Theme, colors::mix};
use eframe::egui::{self, Color32, RichText, Stroke, Ui, pos2, vec2};

/// How serious a message is; picks the colour and icon of a [`message_bar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Severity {
    Info,
    Success,
    Warning,
    Error,
}

impl Severity {
    fn color(self, t: &Theme) -> Color32 {
        match self {
            Severity::Info => t.accent,
            Severity::Success => t.success,
            Severity::Warning => t.warn,
            Severity::Error => t.danger,
        }
    }
}

/// Splits a one-line summary into a bold lead and the rest ("Copy stopped: the disk is full").
fn split_title(summary: &str) -> (&str, &str) {
    for sep in [": ", ". "] {
        if let Some(i) = summary.find(sep) {
            let (lead, rest) = (&summary[..i], summary[i + sep.len()..].trim());
            if !lead.is_empty() && !rest.is_empty() && lead.len() <= 80 {
                return (lead, rest);
            }
        }
    }
    (summary, "")
}

/// Fill of a message bar: a light tint of the severity colour (none in High contrast).
pub(crate) fn bar_fill(t: &Theme, color: Color32) -> Color32 {
    if high_contrast(t) {
        t.surface
    } else {
        mix(t.surface, color, if t.dark { 0.16 } else { 0.08 })
    }
}

fn high_contrast(t: &Theme) -> bool {
    t.text == Color32::WHITE || t.text == Color32::BLACK
}

/// Reserves the icon's column; paint it with [`paint_icon`] once its text is laid out.
fn icon_slot(ui: &mut Ui) -> egui::Rect {
    ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover())
        .0
}

/// Paints the icon in `slot`, centred on the first line of a label in `font` at `label`.
/// `min_line` is the row height a wrapping layout gave that first line (0 elsewhere).
#[allow(clippy::too_many_arguments)]
fn paint_icon(
    ui: &Ui,
    slot: egui::Rect,
    label: egui::Rect,
    font: &egui::FontId,
    min_line: f32,
    severity: Severity,
    color: Color32,
    ink: Color32,
) {
    let line = ui.ctx().fonts_mut(|f| f.row_height(font)).max(min_line);
    let c = pos2(slot.center().x, label.top() + line / 2.0);
    let p = ui.painter();
    p.circle_filled(c, 8.0, color);
    let s = Stroke::new(1.8, ink);
    match severity {
        Severity::Error => {
            p.line_segment([c + vec2(-3.0, -3.0), c + vec2(3.0, 3.0)], s);
            p.line_segment([c + vec2(3.0, -3.0), c + vec2(-3.0, 3.0)], s);
        }
        Severity::Warning => {
            p.line_segment([c + vec2(0.0, -4.0), c + vec2(0.0, 1.0)], s);
            p.circle_filled(c + vec2(0.0, 4.0), 1.1, ink);
        }
        Severity::Info => {
            p.circle_filled(c + vec2(0.0, -4.0), 1.1, ink);
            p.line_segment([c + vec2(0.0, -1.0), c + vec2(0.0, 4.0)], s);
        }
        Severity::Success => {
            let pts = [
                pos2(c.x - 3.5, c.y + 0.2),
                pos2(c.x - 1.0, c.y + 2.8),
                pos2(c.x + 3.6, c.y - 2.6),
            ];
            p.line_segment([pts[0], pts[1]], s);
            p.line_segment([pts[1], pts[2]], s);
        }
    }
}

/// A message bar: icon, bold lead, the rest of the summary, any `actions` and, when the text
/// carries command output or a trace, a Details button that shows it with Copy.
pub(crate) fn message_bar_with(
    ui: &mut Ui,
    severity: Severity,
    text: impl AsRef<str>,
    actions: impl FnOnce(&mut Ui),
) {
    bar(ui, severity, text.as_ref(), Some(actions));
}

/// A validation message under the field it concerns: an error icon and the text, no frame.
pub(crate) fn field_error(ui: &mut Ui, text: &str) {
    let t = Theme::get(ui.ctx());
    ui.add_space(4.0);
    let font = egui::TextStyle::Body.resolve(ui.style());
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let slot = icon_slot(ui);
        let color = crate::theme::colors::readable_accent(t.danger, t.dark);
        let label = ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
        paint_icon(
            ui,
            slot,
            label.rect,
            &font,
            0.0,
            Severity::Error,
            t.danger,
            t.surface,
        );
    });
}

/// [`message_bar_with`] without actions.
pub(crate) fn message_bar(ui: &mut Ui, severity: Severity, text: impl AsRef<str>) {
    bar::<fn(&mut Ui)>(ui, severity, text.as_ref(), None);
}

fn bar<F: FnOnce(&mut Ui)>(ui: &mut Ui, severity: Severity, text: &str, actions: Option<F>) {
    let t = Theme::get(ui.ctx());
    let color = severity.color(&t);
    let message = crate::ui::message::parse(text);
    let (lead, rest) = split_title(&message.summary);
    let hc = high_contrast(&t);
    let border = if hc {
        Stroke::new(2.0, color)
    } else {
        Stroke::new(1.0, mix(t.surface, color, if t.dark { 0.45 } else { 0.35 }))
    };
    let id = ui.scope_id().with(("message-bar", &message.summary));
    ui.push_id(id, |ui| {
        egui::Frame::new()
            .fill(bar_fill(&t, color))
            .stroke(border)
            .corner_radius(t.round(4.0, 32.0))
            .inner_margin(egui::Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let lead_font = egui::FontId::new(
                    egui::TextStyle::Body.resolve(ui.style()).size,
                    crate::ui::fonts::semibold(),
                );
                let (mut lead_rect, mut lead_min) = (egui::Rect::NOTHING, 0.0);
                let slot = ui
                    .horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let slot = icon_slot(ui);
                        ui.vertical(|ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                lead_min = ui.cursor().height();
                                lead_rect = ui
                                    .label(
                                        RichText::new(lead).font(lead_font.clone()).color(t.text),
                                    )
                                    .rect;
                                if !rest.is_empty() {
                                    ui.label(RichText::new(rest).color(t.text));
                                }
                            });
                            // An empty row still takes a line of height, so skip it when unused.
                            if actions.is_none() && message.details.is_none() {
                                return;
                            }
                            let open_id = id.with("details-open");
                            let mut open =
                                ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
                            ui.horizontal_wrapped(|ui| {
                                if let Some(actions) = actions {
                                    actions(ui);
                                }
                                if message.details.is_some() {
                                    let label = if open { "Hide details" } else { "Details" };
                                    if ui
                                        .add(
                                            crate::ui::widgets::icon_text(
                                                crate::theme::glyph::INFO,
                                                label,
                                            )
                                            .small(),
                                        )
                                        .clicked()
                                    {
                                        open = !open;
                                        ui.data_mut(|d| d.insert_temp(open_id, open));
                                    }
                                }
                            });
                            if let (true, Some(details)) = (open, &message.details) {
                                details_box(ui, details);
                            }
                        });
                        slot
                    })
                    .inner;
                paint_icon(
                    ui,
                    slot,
                    lead_rect,
                    &lead_font,
                    lead_min,
                    severity,
                    color,
                    bar_fill(&t, color),
                );
            });
    });
}

fn details_box(ui: &mut Ui, details: &str) {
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
    if ui
        .add(crate::ui::widgets::icon_text(crate::theme::glyph::COPY, "Copy details").small())
        .clicked()
    {
        ui.ctx().copy_text(details.to_owned());
    }
}

/// Raw output folded under a "Details" header, for places that already explain the failure.
pub(crate) fn error_details(ui: &mut Ui, details: &str) {
    egui::CollapsingHeader::new(RichText::new("Details").small())
        .id_salt(("error-details", details))
        .show(ui, |ui| details_box(ui, details));
}

/// A warning bar with "Try again"; true when it was clicked. Keeps diagnostics available
/// without letting command output dominate a narrow pane.
pub(crate) fn inline_error(ui: &mut Ui, summary: &str, detail: &str) -> bool {
    let mut retry = false;
    let message = crate::ui::message::parse(detail);
    let text = if message.summary == summary {
        detail.to_owned()
    } else {
        format!("{summary}: {detail}")
    };
    message_bar_with(ui, Severity::Warning, text, |ui| {
        retry = ui
            .add(crate::ui::widgets::icon_text(crate::theme::glyph::REFRESH, "Try again").small())
            .clicked();
    });
    retry
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(raw: &str) -> Vec<String> {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            message_bar(ui, Severity::Error, raw);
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

    fn height(mut draw: impl FnMut(&mut Ui)) -> f32 {
        let ctx = egui::Context::default();
        let mut h = 0.0;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let top = ui.cursor().top();
            draw(ui);
            h = ui.cursor().top() - top;
        });
        output.textures_delta.clear();
        h
    }

    #[test]
    fn a_bar_without_actions_has_no_empty_row() {
        let plain = height(|ui| message_bar(ui, Severity::Warning, "Files may be lost."));
        let with_action = height(|ui| {
            message_bar_with(ui, Severity::Warning, "Files may be lost.", |ui| {
                let _ = ui.button("Retry");
            })
        });
        assert!(
            with_action - plain > 10.0,
            "plain {plain}, with action {with_action}"
        );
    }

    #[test]
    fn the_icon_centres_on_the_first_line() {
        for draw in [
            (|ui: &mut Ui| message_bar(ui, Severity::Error, "Choose a folder to search."))
                as fn(&mut Ui),
            |ui: &mut Ui| field_error(ui, "Choose a folder to search."),
        ] {
            let ctx = egui::Context::default();
            let mut output = ctx.run_ui(Default::default(), draw);
            output.textures_delta.clear();
            let (mut icon, mut text) = (None, None);
            for shape in &output.shapes {
                match &shape.shape {
                    egui::epaint::Shape::Circle(c) if c.radius > 5.0 => icon = Some(c.center.y),
                    egui::epaint::Shape::Text(t) if text.is_none() => {
                        let row = &t.galley.rows[0];
                        text = Some(t.pos.y + row.rect().center().y);
                    }
                    _ => {}
                }
            }
            let (icon, text) = (icon.unwrap(), text.unwrap());
            assert!((icon - text).abs() <= 1.0, "icon {icon}, text {text}");
        }
    }

    #[test]
    fn short_errors_show_no_details_button() {
        let shown = texts("The disk is full.");
        assert_eq!(shown, ["The disk is full."]);
    }

    #[test]
    fn the_lead_is_split_from_the_rest() {
        assert_eq!(
            split_title("Copy stopped: the disk is full."),
            ("Copy stopped", "the disk is full.")
        );
        assert_eq!(
            split_title("Sign-in failed. Check the account."),
            ("Sign-in failed", "Check the account.")
        );
        assert_eq!(split_title("The disk is full."), ("The disk is full.", ""));
    }

    #[test]
    fn text_reads_on_every_bar_in_every_palette() {
        use crate::settings::Palette;
        use crate::theme::contrast::{TEXT, worst};
        for p in Palette::ALL {
            for dark in [false, true] {
                let s = crate::settings::Settings {
                    palette: p,
                    theme: if dark {
                        crate::settings::ThemeChoice::Dark
                    } else {
                        crate::settings::ThemeChoice::Light
                    },
                    glass: crate::settings::GlassLevel::Off,
                    accent: crate::settings::AccentSource::Palette,
                    ..Default::default()
                };
                let t = Theme::resolve(&s, false);
                for sev in [
                    Severity::Info,
                    Severity::Success,
                    Severity::Warning,
                    Severity::Error,
                ] {
                    let fill = bar_fill(&t, sev.color(&t));
                    let got = worst(t.text, &[fill]);
                    assert!(got >= TEXT, "{p:?} dark={dark} {sev:?}: {got:.2}");
                    let icon = worst(sev.color(&t), &[fill]);
                    assert!(icon >= 3.0, "{p:?} dark={dark} {sev:?} icon: {icon:.2}");
                }
            }
        }
    }
}
