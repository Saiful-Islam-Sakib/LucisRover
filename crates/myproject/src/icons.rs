use eframe::egui::{Color32, Painter, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};

use crate::design::{HOVER, MUTED, SELECTED, TEXT};

#[derive(Clone, Copy)]
pub enum Icon {
    Back,
    Forward,
    Up,
    Refresh,
    Search,
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
    Folder,
    NewFolder,
    File,
    Drive,
    Linux,
    Terminal,
    Star,
    Storage,
    Eject,
    Recent,
}

pub fn draw(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint(&ui.painter_at(rect), rect, icon, color);
    response
}

pub fn button(ui: &mut Ui, icon: Icon, tooltip: &str, enabled: bool) -> Response {
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            let (rect, response) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
            let fill = if response.is_pointer_button_down_on() {
                SELECTED
            } else if response.hovered() {
                HOVER
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(rect, 6.0, fill);
            let color = if response.enabled() { TEXT } else { MUTED };
            paint(&ui.painter_at(rect), rect, icon, color);
            response
        })
        .inner;
    response.on_hover_text(tooltip)
}

pub fn labeled_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let text_color = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        ui.style().text_styles[&eframe::egui::TextStyle::Button].clone(),
        text_color,
    );
    let width = 50.0 + galley.size().x;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click());
    let fill = if response.is_pointer_button_down_on() {
        SELECTED
    } else if response.hovered() {
        HOVER
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 6.0, fill);
    paint(
        &ui.painter_at(rect),
        Rect::from_center_size(
            eframe::egui::pos2(rect.left() + 22.0, rect.center().y),
            vec2(18.0, 18.0),
        ),
        icon,
        text_color,
    );
    ui.painter().galley(
        eframe::egui::pos2(rect.left() + 38.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    response.on_hover_text(label)
}

fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let size = rect.width().min(rect.height());
    let point = |x: f32, y: f32| {
        pos2(
            rect.center().x + (x - 0.5) * size,
            rect.center().y + (y - 0.5) * size,
        )
    };
    let stroke = Stroke::new((size / 12.0).clamp(1.2, 1.8), color);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(
            points.iter().map(|&(x, y)| point(x, y)).collect(),
            stroke,
        ));
    };
    let closed = |points: &[(f32, f32)]| {
        painter.add(Shape::closed_line(
            points.iter().map(|&(x, y)| point(x, y)).collect(),
            stroke,
        ));
    };
    let segment = |a: (f32, f32), b: (f32, f32)| {
        painter.line_segment([point(a.0, a.1), point(b.0, b.1)], stroke);
    };

    match icon {
        Icon::Back | Icon::Forward | Icon::Up => match icon {
            Icon::Back => {
                segment((0.76, 0.5), (0.24, 0.5));
                segment((0.24, 0.5), (0.48, 0.27));
                segment((0.24, 0.5), (0.48, 0.73));
            }
            Icon::Forward => {
                segment((0.24, 0.5), (0.76, 0.5));
                segment((0.76, 0.5), (0.52, 0.27));
                segment((0.76, 0.5), (0.52, 0.73));
            }
            Icon::Up => {
                segment((0.5, 0.76), (0.5, 0.24));
                segment((0.5, 0.24), (0.27, 0.48));
                segment((0.5, 0.24), (0.73, 0.48));
            }
            _ => unreachable!(),
        },
        Icon::Refresh => {
            let angle = 5.4_f32;
            let arc: Vec<_> = (0..=32)
                .map(|step| {
                    let a = angle * step as f32 / 32.0;
                    point(0.5 + 0.32 * a.cos(), 0.5 + 0.32 * a.sin())
                })
                .collect();
            painter.add(Shape::line(arc, stroke));
            let tip = (0.5 + 0.32 * angle.cos(), 0.5 + 0.32 * angle.sin());
            let tangent = (-angle.sin(), angle.cos());
            let base = (tip.0 - tangent.0 * 0.16, tip.1 - tangent.1 * 0.16);
            let wing = 0.1;
            segment(tip, (base.0 - tangent.1 * wing, base.1 + tangent.0 * wing));
            segment(tip, (base.0 + tangent.1 * wing, base.1 - tangent.0 * wing));
        }
        Icon::Search => {
            painter.circle_stroke(point(0.42, 0.42), size * 0.26, stroke);
            segment((0.61, 0.61), (0.86, 0.86));
        }
        Icon::Home => {
            line(&[(0.12, 0.47), (0.5, 0.15), (0.88, 0.47)]);
            line(&[(0.24, 0.43), (0.24, 0.85), (0.76, 0.85), (0.76, 0.43)]);
            line(&[(0.44, 0.85), (0.44, 0.6), (0.58, 0.6), (0.58, 0.85)]);
        }
        Icon::Desktop => {
            closed(&[(0.12, 0.18), (0.88, 0.18), (0.88, 0.7), (0.12, 0.7)]);
            line(&[(0.5, 0.7), (0.5, 0.84), (0.32, 0.84), (0.68, 0.84)]);
        }
        Icon::Documents | Icon::File => {
            closed(&[
                (0.25, 0.12),
                (0.62, 0.12),
                (0.8, 0.3),
                (0.8, 0.88),
                (0.25, 0.88),
            ]);
            line(&[(0.62, 0.12), (0.62, 0.3), (0.8, 0.3)]);
            line(&[(0.36, 0.5), (0.68, 0.5)]);
            line(&[(0.36, 0.65), (0.68, 0.65)]);
        }
        Icon::Downloads => {
            line(&[(0.5, 0.12), (0.5, 0.65)]);
            line(&[(0.3, 0.46), (0.5, 0.66), (0.7, 0.46)]);
            line(&[(0.2, 0.72), (0.2, 0.86), (0.8, 0.86), (0.8, 0.72)]);
        }
        Icon::Pictures => {
            closed(&[(0.12, 0.2), (0.88, 0.2), (0.88, 0.8), (0.12, 0.8)]);
            painter.circle_stroke(point(0.68, 0.37), size * 0.07, stroke);
            line(&[
                (0.2, 0.7),
                (0.42, 0.49),
                (0.55, 0.61),
                (0.68, 0.5),
                (0.84, 0.68),
            ]);
        }
        Icon::Music => {
            line(&[(0.6, 0.2), (0.6, 0.7), (0.35, 0.76)]);
            line(&[(0.6, 0.2), (0.82, 0.15), (0.82, 0.63)]);
            line(&[(0.6, 0.34), (0.82, 0.29)]);
            painter.circle_stroke(point(0.3, 0.78), size * 0.1, stroke);
            painter.circle_stroke(point(0.76, 0.69), size * 0.1, stroke);
        }
        Icon::Videos => {
            closed(&[(0.12, 0.22), (0.88, 0.22), (0.88, 0.78), (0.12, 0.78)]);
            painter.add(Shape::closed_line(
                vec![point(0.43, 0.37), point(0.66, 0.5), point(0.43, 0.63)],
                stroke,
            ));
        }
        Icon::Folder | Icon::NewFolder => {
            line(&[
                (0.12, 0.3),
                (0.42, 0.3),
                (0.53, 0.42),
                (0.88, 0.42),
                (0.84, 0.82),
                (0.16, 0.82),
                (0.12, 0.3),
            ]);
            if matches!(icon, Icon::NewFolder) {
                segment((0.5, 0.51), (0.5, 0.73));
                segment((0.39, 0.62), (0.61, 0.62));
            }
        }
        Icon::Drive => {
            closed(&[(0.14, 0.26), (0.86, 0.26), (0.86, 0.76), (0.14, 0.76)]);
            segment((0.14, 0.58), (0.86, 0.58));
            painter.circle_filled(point(0.7, 0.68), size * 0.04, color);
            painter.circle_filled(point(0.8, 0.68), size * 0.04, color);
        }
        Icon::Linux => {
            painter.circle_stroke(point(0.5, 0.32), size * 0.18, stroke);
            painter.circle_stroke(point(0.5, 0.66), size * 0.27, stroke);
            segment((0.4, 0.34), (0.35, 0.22));
            segment((0.6, 0.34), (0.65, 0.22));
            segment((0.45, 0.31), (0.46, 0.31));
            segment((0.55, 0.31), (0.56, 0.31));
        }
        Icon::Terminal => {
            line(&[(0.16, 0.28), (0.43, 0.5), (0.16, 0.72)]);
            line(&[(0.5, 0.72), (0.84, 0.72)]);
        }
        Icon::Star => {
            closed(&[
                (0.5, 0.1),
                (0.62, 0.38),
                (0.92, 0.4),
                (0.69, 0.59),
                (0.77, 0.9),
                (0.5, 0.73),
                (0.23, 0.9),
                (0.31, 0.59),
                (0.08, 0.4),
                (0.38, 0.38),
            ]);
        }
        Icon::Storage => {
            for y in [0.2, 0.43, 0.66] {
                closed(&[(0.18, y), (0.82, y), (0.82, y + 0.15), (0.18, y + 0.15)]);
                painter.circle_filled(point(0.69, y + 0.075), size * 0.025, color);
            }
        }
        Icon::Eject => {
            line(&[(0.2, 0.72), (0.5, 0.25), (0.8, 0.72), (0.2, 0.72)]);
            segment((0.2, 0.84), (0.8, 0.84));
        }
        Icon::Recent => {
            painter.circle_stroke(point(0.5, 0.5), size * 0.36, stroke);
            line(&[(0.5, 0.26), (0.5, 0.51), (0.69, 0.61)]);
        }
    }
}
