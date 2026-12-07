//! Wallpaper gradients, brightness and window painting.

use super::{
    colors::{hex, mix},
    tokens::Theme,
};
use crate::settings::Wallpaper;
use egui::{Color32, Pos2};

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
