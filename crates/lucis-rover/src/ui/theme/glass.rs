//! Glass panel geometry and floating-surface compositing.

use super::{paint::sheen_shapes, tokens::Theme};
use egui::{Color32, Pos2, Rect, Shadow, Vec2};

/// Glass for floating surfaces (menus, popups, tooltips, toasts, dialogs): their fill is
/// translucent (see [`Theme::glass_fill`]); this lays the sheen over each frame's background,
/// under its contents. Call once per frame after all UI is built.
pub(crate) fn glass_pass(ctx: &egui::Context) {
    use egui::{Order, Shape, layers::ShapeIdx};
    let t = Theme::get(ctx);
    if t.gloss <= 0.0 && t.liquid.is_none() {
        return;
    }
    // Only real areas: bare layer painters (drop overlay, drag label) have no area state.
    let layers: Vec<egui::LayerId> = ctx.memory(|m| {
        m.layer_ids()
            .filter(|l| matches!(l.order, Order::Middle | Order::Foreground | Order::Tooltip))
            .filter(|l| m.area_rect(l.id).is_some())
            .collect()
    });
    ctx.graphics_mut(|g| {
        for layer in layers {
            let Some(list) = g.get_mut(layer) else {
                continue;
            };
            if list.is_empty() {
                continue;
            }
            // A Frame reserves the layer's first shape for its background (shadow + rect).
            list.mutate_shape(ShapeIdx(0), |cs| {
                let frame = match &cs.shape {
                    Shape::Rect(r) => Some(r.clone()),
                    Shape::Vec(v) => v.iter().rev().find_map(|s| match s {
                        Shape::Rect(r) => Some(r.clone()),
                        _ => None,
                    }),
                    _ => None,
                };
                let Some(frame) = frame.filter(|r| r.fill.a() > 0 && r.blur_width == 0.0) else {
                    return;
                };
                let radius = frame.corner_radius.nw as f32;
                let extra = match t.liquid {
                    Some(l) => vec![
                        glass_fill_mesh(
                            frame.rect,
                            radius,
                            Color32::TRANSPARENT,
                            l.frost * 0.5,
                            if t.dark { 0.06 } else { 0.2 } * l.rim / 0.55,
                        ),
                        rim_mesh(frame.rect, radius, l.rim, t.dark),
                    ],
                    None => sheen_shapes(frame.rect, radius, &t, 0.8, false),
                };
                if extra.is_empty() {
                    return;
                }
                let orig = std::mem::replace(&mut cs.shape, Shape::Noop);
                cs.shape = Shape::Vec(std::iter::once(orig).chain(extra).collect());
            });
        }
    });
}

pub(super) fn outline(rect: Rect, radius: f32) -> Vec<Pos2> {
    let mut points = Vec::new();
    egui::epaint::tessellator::path::rounded_rectangle(
        &mut points,
        egui::epaint::RoundedRect::new(
            rect,
            radius.min(rect.height() / 2.0).min(rect.width() / 2.0),
        ),
    );
    points
}

/// A rim along the outline, lit like glass: bright where it faces the light (top-left), a
/// softer glint opposite (bottom-right), faint elsewhere.
pub(super) fn rim_mesh(rect: Rect, radius: f32, strength: f32, dark: bool) -> egui::Shape {
    let points = outline(rect, radius);
    let n = points.len();
    let mut mesh = egui::Mesh::default();
    if n < 3 {
        return egui::Shape::Noop;
    }
    let light = Vec2::new(-0.55, -1.0).normalized();
    let base = if dark { 0.16 } else { 0.45 };
    for i in 0..n {
        let prev = points[(i + n - 1) % n];
        let next = points[(i + 1) % n];
        let tangent = (next - prev).normalized();
        let mut normal = Vec2::new(tangent.y, -tangent.x);
        if normal.dot(points[i] - rect.center()) < 0.0 {
            normal = -normal;
        }
        let lit = normal.dot(light).max(0.0).powf(1.5);
        let glint = (-normal.dot(light)).max(0.0).powf(2.0) * 0.45;
        let a = (strength * (base + (1.0 - base) * (lit + glint))).clamp(0.0, 1.0);
        let c = Color32::from_white_alpha((a * 255.0) as u8);
        mesh.colored_vertex(points[i], c);
        mesh.colored_vertex(points[i] - normal * 1.25, c.gamma_multiply(0.7));
    }
    for i in 0..n as u32 {
        let j = (i + 1) % n as u32;
        mesh.add_triangle(2 * i, 2 * j, 2 * i + 1);
        mesh.add_triangle(2 * j, 2 * j + 1, 2 * i + 1);
    }
    egui::Shape::mesh(mesh)
}

/// A translucent `fill` with a milky `frost` haze and a `glow` that is brightest at the top
/// (the glass catching light).
pub(super) fn glass_fill_mesh(
    rect: Rect,
    radius: f32,
    fill: Color32,
    frost: f32,
    glow: f32,
) -> egui::Shape {
    let points = outline(rect, radius);
    let mut path = egui::epaint::tessellator::Path::default();
    path.add_line_loop(&points);
    let mut mesh = egui::Mesh::default();
    path.fill(1.0, Color32::WHITE, &mut mesh);
    // Premultiplied, in gamma space like egui's own blending.
    let fill = fill.to_array().map(|c| c as f32);
    for v in &mut mesh.vertices {
        let edge = v.color.a() as f32 / 255.0;
        let y = ((v.pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        let white = (frost + glow * (1.0 - y / 0.5).max(0.0).powi(2)).min(1.0);
        let [r, g, b, a] = fill.map(|c| ((c * (1.0 - white) + 255.0 * white) * edge) as u8);
        v.color = Color32::from_rgba_premultiplied(r, g, b, a);
    }
    egui::Shape::mesh(mesh)
}

/// Shapes for a Liquid Glass panel (sidebar, sheet, drawer, pills). `weight` scales the fill
/// for nested elements (0 = rim only); panels of weight ≥ 1 cast a shadow. Empty in the
/// classic look.
pub(crate) fn glass_shapes(rect: Rect, radius: f32, t: &Theme, weight: f32) -> Vec<egui::Shape> {
    let Some(l) = t.liquid else { return Vec::new() };
    let glow = if t.dark { 0.07 } else { 0.22 } * l.rim / 0.55;
    let mut out = Vec::new();
    if weight >= 1.0 && rect.height() > 48.0 && l.shadow > 0.0 {
        let a = l.shadow * if t.dark { 150.0 } else { 60.0 };
        let shadow = Shadow {
            offset: [0, (2.0 + 6.0 * l.shadow) as i8],
            blur: (6.0 + 22.0 * l.shadow) as u8,
            spread: 0,
            color: Color32::from_black_alpha(a as u8),
        };
        out.push(shadow.as_shape(rect, radius).into());
    }
    let w = weight.min(1.6);
    out.push(glass_fill_mesh(
        rect,
        radius,
        l.fill.gamma_multiply(w.min(1.0)),
        l.frost * w,
        glow * w.min(1.0),
    ));
    out.push(rim_mesh(rect, radius, l.rim, t.dark));
    out
}

/// Paints a Liquid Glass panel (see [`glass_shapes`]).
pub(crate) fn glass_panel(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    t: &Theme,
    weight: f32,
) {
    painter.extend(glass_shapes(rect, radius, t, weight));
}
