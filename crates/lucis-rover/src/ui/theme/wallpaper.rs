//! Wallpaper gradients, brightness and window painting.

use super::{
    colors::{hex, mix},
    tokens::Theme,
};
use crate::settings::Wallpaper;
use egui::{Color32, Pos2, Rect};

// ---- Liquid Glass ---------------------------------------------------------------------

/// Soft color blobs of a wallpaper: (center x, center y, radius x, radius y, color), all
/// relative to the window, painted over `base` in reverse order (the first is on top).
pub(super) type Blob = (f32, f32, f32, f32, u32);

pub(super) fn wallpaper_spec(w: Wallpaper, dark: bool) -> (u32, &'static [Blob]) {
    match (w, dark) {
        (Wallpaper::Aurora, true) => (
            0x141824,
            &[
                (0.12, 0.18, 0.60, 0.70, 0x3b5bdb),
                (0.85, 0.12, 0.55, 0.60, 0x9c36b5),
                (0.78, 0.92, 0.60, 0.70, 0x0ca678),
                (0.20, 0.95, 0.50, 0.55, 0xe8590c),
            ],
        ),
        (Wallpaper::Aurora, false) => (
            0xeef1f8,
            &[
                (0.12, 0.18, 0.60, 0.70, 0xa5c8ff),
                (0.85, 0.12, 0.55, 0.60, 0xf1b8ff),
                (0.78, 0.92, 0.60, 0.70, 0xa6f0d0),
                (0.20, 0.95, 0.50, 0.55, 0xffd3a8),
            ],
        ),
        (Wallpaper::Ocean, true) => (
            0x0d1520,
            &[
                (0.20, 0.10, 0.70, 0.80, 0x1971c2),
                (0.90, 0.90, 0.70, 0.80, 0x0b7285),
            ],
        ),
        (Wallpaper::Ocean, false) => (
            0xeef4fa,
            &[
                (0.20, 0.10, 0.70, 0.80, 0xbcdcff),
                (0.90, 0.90, 0.70, 0.80, 0xb2f2f7),
            ],
        ),
        (Wallpaper::Sunset, true) => (
            0x1c1218,
            &[
                (0.15, 0.15, 0.70, 0.80, 0xc2255c),
                (0.90, 0.85, 0.70, 0.80, 0xf08c00),
            ],
        ),
        (Wallpaper::Sunset, false) => (
            0xfaf1ee,
            &[
                (0.15, 0.15, 0.70, 0.80, 0xffc2d6),
                (0.90, 0.85, 0.70, 0.80, 0xffe0a8),
            ],
        ),
        (Wallpaper::Graphite, true) => (0x15171b, &[(0.30, 0.20, 0.80, 0.80, 0x343a40)]),
        (Wallpaper::Graphite, false) => (0xe4e7ec, &[(0.30, 0.20, 0.80, 0.80, 0xffffff)]),
        (Wallpaper::Plain, true) => (0x020203, &[(0.25, 0.05, 0.90, 0.70, 0x15161a)]),
        (Wallpaper::Plain, false) => (0xeeeff2, &[(0.25, 0.05, 0.90, 0.70, 0xffffff)]),
    }
}

/// The wallpaper color at a relative position (0–1 on both axes).
pub(crate) fn wallpaper_color(w: Wallpaper, dark: bool, x: f32, y: f32) -> Color32 {
    let (base, blobs) = wallpaper_spec(w, dark);
    let mut c = hex(base);
    for &(cx, cy, rx, ry, color) in blobs.iter().rev() {
        let d = (((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2)).sqrt();
        // Like CSS `radial-gradient(color 0%, transparent 60%)`, eased.
        let a = (1.0 - d / 0.6).clamp(0.0, 1.0);
        c = mix(c, hex(color), a * a * (3.0 - 2.0 * a));
    }
    // Calm it down so text stays readable on top.
    if dark {
        mix(c, hex(0x080a12), 0.38)
    } else {
        mix(c, Color32::WHITE, 0.18)
    }
}

/// [`wallpaper_color`] at a brightness (1 = as designed; below dims, above lightens).
pub(crate) fn wallpaper_shade(
    w: Wallpaper,
    dark: bool,
    brightness: f32,
    x: f32,
    y: f32,
) -> Color32 {
    let c = wallpaper_color(w, dark, x, y);
    if brightness < 1.0 {
        mix(c, Color32::BLACK, (1.0 - brightness) / 0.7 * 0.85)
    } else {
        mix(c, Color32::WHITE, (brightness - 1.0) * 0.6)
    }
}

/// Paints the backing of a floating glass sheet such as Settings: its glass fill over the
/// wallpaper as the window shows it at `rect`, rounded by `radius` and opaque. egui can't blur
/// what lies behind a sheet, and the busy file list showing through a translucent fill
/// competes with the sheet's own text; over the wallpaper the sheet still takes on its colours.
/// Does nothing in the classic look.
pub(crate) fn paint_glass_sheet(
    painter: &egui::Painter,
    window: Rect,
    rect: Rect,
    radius: f32,
    t: &Theme,
) {
    let Some(l) = t.liquid else { return };
    let mut path = egui::epaint::tessellator::Path::default();
    path.add_line_loop(&super::glass::outline(rect, radius));
    let mut mesh = egui::Mesh::default();
    path.fill(1.0, Color32::WHITE, &mut mesh);
    let fill = t.glass_fill();
    for v in &mut mesh.vertices {
        // The fill leaves anti-aliasing coverage in the alpha channel.
        let coverage = v.color.a() as f32 / 255.0;
        let x = ((v.pos.x - window.left()) / window.width().max(1.0)).clamp(0.0, 1.0);
        let y = ((v.pos.y - window.top()) / window.height().max(1.0)).clamp(0.0, 1.0);
        let behind = wallpaper_shade(l.wallpaper, t.dark, l.brightness, x, y);
        v.color = sheet_color(fill, behind, coverage);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// `fill` composited over the opaque `behind` colour, then scaled by edge `coverage`
/// (premultiplied, in gamma space like egui's own blending).
fn sheet_color(fill: Color32, behind: Color32, coverage: f32) -> Color32 {
    let [r, g, b, a] = fill.to_srgba_unmultiplied();
    let a = a as f32 / 255.0;
    let over = |f: u8, w: u8| f as f32 * a + w as f32 * (1.0 - a);
    let [r, g, b] = [
        over(r, behind.r()),
        over(g, behind.g()),
        over(b, behind.b()),
    ];
    let c = coverage.clamp(0.0, 1.0);
    Color32::from_rgba_premultiplied(
        (r * c).round() as u8,
        (g * c).round() as u8,
        (b * c).round() as u8,
        (255.0 * c).round() as u8,
    )
}

/// Paints the Liquid Glass wallpaper over the whole window, under everything else.
pub(crate) fn paint_wallpaper(ctx: &egui::Context, t: &Theme) {
    let Some(l) = t.liquid else { return };
    let rect = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::background());
    let (nx, ny) = (40, 28);
    let mut mesh = egui::Mesh::default();
    for j in 0..=ny {
        for i in 0..=nx {
            let (u, v) = (i as f32 / nx as f32, j as f32 / ny as f32);
            let pos = Pos2::new(
                rect.left() + u * rect.width(),
                rect.top() + v * rect.height(),
            );
            mesh.colored_vertex(
                pos,
                wallpaper_shade(l.wallpaper, t.dark, l.brightness, u, v),
            );
        }
    }
    let w = nx + 1;
    for j in 0..ny {
        for i in 0..nx {
            let a = j * w + i;
            mesh.add_triangle(a, a + 1, a + w);
            mesh.add_triangle(a + 1, a + w + 1, a + w);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::sheet_color;
    use egui::Color32;

    #[test]
    fn a_sheet_is_opaque_inside_so_nothing_behind_it_shows_through() {
        let glass = Color32::from_rgba_unmultiplied(250, 250, 252, 235);
        let wallpaper = Color32::from_rgb(240, 120, 90);
        let inside = sheet_color(glass, wallpaper, 1.0);
        assert_eq!(inside.a(), 255);
        // Mostly the glass, tinted a little by the wallpaper.
        assert!(inside.r() > 240 && inside.g() < 250 && inside.g() > 230);
    }

    #[test]
    fn the_anti_aliased_edge_fades_with_coverage() {
        let glass = Color32::from_rgba_unmultiplied(20, 22, 28, 230);
        let wallpaper = Color32::from_rgb(60, 20, 40);
        let full = sheet_color(glass, wallpaper, 1.0);
        let half = sheet_color(glass, wallpaper, 0.5);
        assert_eq!(half.a(), 128);
        assert!(half.r().abs_diff(full.r() / 2) <= 1);
        assert_eq!(sheet_color(glass, wallpaper, 0.0), Color32::TRANSPARENT);
    }
}
