//! Palette seeds, density and appearance-derived colours.

use super::{
    colors::{hex, mix, readable_accent},
    tokens::{Liquid, Look, Theme},
};
use crate::settings::{Density, FolderTint, GlassLevel, Palette};
use egui::Color32;

/// Seed colors for a palette; the rest are derived.
pub(super) struct Seeds {
    pub(super) canvas: u32,
    pub(super) chrome: u32,
    pub(super) surface: u32,
    pub(super) text: u32,
    pub(super) accent: u32,
}

pub(super) fn seeds(p: Palette, dark: bool) -> Option<Seeds> {
    let s = |canvas, chrome, surface, text, accent| {
        Some(Seeds {
            canvas,
            chrome,
            surface,
            text,
            accent,
        })
    };
    match (p, dark) {
        (Palette::Default, _) => None,
        (Palette::Midnight, true) => s(0x0b0f18, 0x161c29, 0x10151f, 0xdfe6f5, 0x7aa2ff),
        (Palette::Midnight, false) => s(0xe6ebf5, 0xeef2f9, 0xffffff, 0x1c2433, 0x3355cc),
        (Palette::Graphite, true) => s(0x151515, 0x262626, 0x1c1c1c, 0xe8e8e8, 0xb4bfcc),
        (Palette::Graphite, false) => s(0xe9e9e9, 0xf3f3f3, 0xffffff, 0x202020, 0x4f5966),
        (Palette::Nord, true) => s(0x262b35, 0x363d4b, 0x2e3440, 0xeceff4, 0x88c0d0),
        (Palette::Nord, false) => s(0xd8dee9, 0xe5e9f0, 0xf4f6f9, 0x2e3440, 0x5e81ac),
        (Palette::Solarized, true) => s(0x00212b, 0x073642, 0x002b36, 0xe4dfcc, 0x4aa3e0),
        (Palette::Solarized, false) => s(0xe6dfc8, 0xeee8d5, 0xfdf6e3, 0x3b4a50, 0x268bd2),
        (Palette::Mocha, true) => s(0x15151f, 0x252536, 0x1e1e2e, 0xcdd6f4, 0xcba6f7),
        (Palette::Mocha, false) => s(0xdce0e8, 0xe6e9ef, 0xeff1f5, 0x4c4f69, 0x8839ef),
        (Palette::Forest, true) => s(0x111612, 0x1f2621, 0x171d19, 0xe2e8e3, 0x7fd18b),
        (Palette::Forest, false) => s(0xe2e8df, 0xeef2ec, 0xfbfcfa, 0x1f2a22, 0x2e7d32),
        (Palette::HighContrast, true) => s(0x000000, 0x000000, 0x000000, 0xffffff, 0xffff00),
        (Palette::HighContrast, false) => s(0xffffff, 0xffffff, 0xffffff, 0x000000, 0x1a0dab),
    }
}

impl Theme {
    /// The theme for a full set of appearance choices.
    pub fn build(look: Look) -> Self {
        let dark = look.dark;
        let mut t = Self::new(dark, look.density);
        if let Some(s) = seeds(look.palette, dark) {
            let hc = look.palette == Palette::HighContrast;
            let (surface, text) = (hex(s.surface), hex(s.text));
            t.canvas = hex(s.canvas);
            t.chrome = hex(s.chrome);
            t.surface = surface;
            t.text = text;
            t.muted = mix(text, surface, if hc { 0.15 } else { 0.35 });
            t.faint = mix(text, surface, if hc { 0.3 } else { 0.52 });
            t.line = mix(surface, text, if hc { 0.55 } else { 0.11 });
            t.hover = mix(surface, text, if hc { 0.2 } else { 0.06 });
            t.pressed = mix(surface, text, if hc { 0.3 } else { 0.1 });
            t.accent = hex(s.accent);
        }
        if let Some(a) = look.accent {
            t.accent = readable_accent(a, dark);
        }
        if seeds(look.palette, dark).is_some() || look.accent.is_some() {
            t.selected = mix(t.surface, t.accent, if dark { 0.2 } else { 0.14 });
            t.accent_soft = mix(t.surface, t.accent, if dark { 0.22 } else { 0.15 });
            t.compressed = t.accent;
        }
        t.folder = match look.folder {
            FolderTint::Classic => t.folder,
            FolderTint::Accent => t.accent,
            FolderTint::Neutral => mix(t.muted, t.surface, 0.15),
        };
        let alpha = |c: Color32, a: f32| {
            Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0).round() as u8)
        };
        let op = look.opacity.clamp(0.5, 1.0);
        t.chrome_bg = alpha(t.chrome, if look.backdrop { 0.45 * op } else { op });
        t.surface_bg = alpha(t.surface, op);
        if look.backdrop || op < 1.0 {
            // Overlays instead of solid tints so hover/selection read the same on any background.
            t.hover = alpha(t.text, if dark { 0.07 } else { 0.05 });
            t.pressed = alpha(t.text, if dark { 0.11 } else { 0.08 });
            t.selected = alpha(t.accent, if dark { 0.24 } else { 0.16 });
        }
        t.simple_icons = look.simple_icons;
        // High contrast stays solid: no translucency, no sheen.
        let hc = look.palette == Palette::HighContrast;
        t.gloss = if hc { 0.0 } else { look.gloss.clamp(0.0, 1.0) };
        if !hc && look.glass != GlassLevel::Off {
            let g = look.tuning;
            let clear = 1.0 - g.transparency.clamp(0.0, 1.0);
            // Dark glass is smoke (a dark fill), not a gray wash; light glass is milk.
            let (base, a) = if dark {
                (hex(0x0b0c10), 0.12 + 0.72 * clear)
            } else {
                (Color32::WHITE, 0.14 + 0.62 * clear)
            };
            let (base, a) = match g.tint {
                Some((c, s)) => (mix(base, c, 0.55 * s), (a + 0.12 * s).min(1.0)),
                None => (base, a),
            };
            let radius = g.radius.clamp(0.0, 16.0);
            t.liquid = Some(Liquid {
                fill: alpha(base, a),
                frost: g.frost.clamp(0.0, 1.0) * if dark { 0.10 } else { 0.22 },
                rim: g.rim.clamp(0.0, 1.0),
                shadow: g.shadow.clamp(0.0, 1.0),
                // egui can't blur, so busy content behind would show through: stay frosted.
                popup: 0.985 - 0.08 * g.transparency.clamp(0.0, 1.0),
                radius,
                wallpaper: look.wallpaper,
                brightness: g.brightness.clamp(0.3, 1.5),
                tint: g.tint,
            });
            // Glass lowers contrast behind text: lift secondary text toward the main color.
            t.muted = mix(t.muted, t.text, 0.3);
            t.faint = mix(t.faint, t.text, 0.4);
            t.chrome_bg = Color32::TRANSPARENT;
            t.surface_bg = Color32::TRANSPARENT;
            t.hover = alpha(t.text, if dark { 0.08 } else { 0.06 });
            t.pressed = alpha(t.text, if dark { 0.13 } else { 0.10 });
            t.selected = alpha(t.accent, if dark { 0.28 } else { 0.18 });
            t.accent_soft = alpha(t.accent, if dark { 0.24 } else { 0.16 });
            t.line = if dark {
                Color32::from_white_alpha(30)
            } else {
                Color32::from_black_alpha(22)
            };
        }
        super::contrast::solve(&mut t, &look);
        t
    }

    pub fn new(dark: bool, density: Density) -> Self {
        let (row, side_row, sidebar, font) = match density {
            Density::Compact => (36.0, 34.0, 218.0, 14.0),
            Density::Comfortable => (46.0, 39.0, 230.0, 15.0),
        };
        if dark {
            Self {
                dark,
                canvas: hex(0x14171d),
                chrome: hex(0x202329),
                chrome_bg: hex(0x202329),
                surface: hex(0x191c22),
                surface_bg: hex(0x191c22),
                simple_icons: false,
                gloss: 0.0,
                liquid: None,
                text: hex(0xe3e6ed),
                muted: hex(0xa0a7b5),
                faint: hex(0x727b8a),
                line: hex(0x2c3038),
                hover: hex(0x262a32),
                pressed: hex(0x30353e),
                selected: hex(0x26374d),
                accent: hex(0x8bbaff),
                accent_soft: hex(0x2c3b50),
                folder: hex(0xe4b553),
                danger: hex(0xff7b72),
                warn: hex(0xe3b341),
                success: hex(0x6ccb5f),
                stroke: hex(0x6b6e74),
                compressed: hex(0x8bbaff),
                encrypted: hex(0x7fd18b),
                row,
                side_row,
                sidebar,
                font,
            }
        } else {
            Self {
                dark,
                canvas: hex(0xeef0f3),
                chrome: hex(0xf5f6f8),
                chrome_bg: hex(0xf5f6f8),
                surface: hex(0xffffff),
                surface_bg: hex(0xffffff),
                simple_icons: false,
                gloss: 0.0,
                liquid: None,
                text: hex(0x242832),
                muted: hex(0x687080),
                faint: hex(0x969dab),
                line: hex(0xe8eaee),
                hover: hex(0xf1f3f6),
                pressed: hex(0xe6e9ee),
                selected: hex(0xeaf2fe),
                accent: hex(0x2468c7),
                accent_soft: hex(0xe4edfa),
                folder: hex(0xd59820),
                danger: hex(0xc62828),
                warn: hex(0x9a6700),
                success: hex(0x0f7b0f),
                stroke: hex(0x898a8c),
                compressed: hex(0x1f5fd1),
                encrypted: hex(0x2e7d32),
                row,
                side_row,
                sidebar,
                font,
            }
        }
    }
}

/// The colour of a file category (archives, images, code, media, programs), by extension.
pub fn file_type_color(ext: &str, t: &Theme) -> Color32 {
    match ext {
        "pdf" => hex(0xc26060),
        "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" | "zst" => hex(0x9a79b9),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "heic" | "tif"
        | "tiff" => hex(0x479b83),
        "rs" | "c" | "h" | "cpp" | "hpp" | "cs" | "js" | "ts" | "tsx" | "jsx" | "py" | "go"
        | "java" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "css" | "sh" | "ps1"
        | "bat" | "cmd" | "sql" => hex(0x648ec6),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "mp4" | "mkv" | "avi" | "mov" | "webm" => {
            hex(0xc27a3c)
        }
        "exe" | "msi" | "dll" => hex(0x6c7a89),
        _ => t.muted,
    }
}
