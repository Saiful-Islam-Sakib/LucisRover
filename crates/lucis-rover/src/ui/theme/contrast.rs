//! Contrast solving: secondary text, status colours, accent and edges are moved only as far as
//! needed to read on every background the theme can put behind them (WCAG 4.5:1 for text,
//! 3:1 for control edges).

use super::{
    colors::{contrast, hex, mix},
    tokens::{Look, Theme},
    wallpaper::wallpaper_shade,
};
use egui::Color32;

/// Minimum contrast for text.
pub(crate) const TEXT: f32 = 4.5;
/// Minimum contrast for control edges and progress tracks.
pub(crate) const EDGE: f32 = 3.0;

/// `fill` laid over the opaque `behind`.
fn over(fill: Color32, behind: Color32) -> Color32 {
    let [r, g, b, a] = fill.to_srgba_unmultiplied();
    let a = a as f32 / 255.0;
    let o = |f: u8, w: u8| (f as f32 * a + w as f32 * (1.0 - a)).round() as u8;
    Color32::from_rgb(o(r, behind.r()), o(g, behind.g()), o(b, behind.b()))
}

/// The opaque colours text and controls can end up on in this look.
pub(crate) fn backgrounds(t: &Theme, look: &Look) -> Vec<Color32> {
    let mut out = vec![t.surface, t.canvas, t.chrome];
    if let Some(l) = t.liquid {
        // shortcut: samples a 5×5 grid and the base frost, not the top glow; a finer check
        // would need the painted frame.
        let popup = t.glass_fill();
        for i in 0..5 {
            for j in 0..5 {
                let (x, y) = (i as f32 / 4.0, j as f32 / 4.0);
                let behind = wallpaper_shade(l.wallpaper, t.dark, l.brightness, x, y);
                out.push(mix(over(l.fill, behind), Color32::WHITE, l.frost));
                out.push(over(popup, behind));
            }
        }
    } else if look.backdrop || look.opacity < 1.0 {
        // A backdrop is Windows' material (its documented fallback colours); reduced opacity
        // shows whatever window is behind, so both extremes.
        let behind: &[Color32] = match (look.backdrop, look.opacity < 1.0, t.dark) {
            (_, true, _) => &[Color32::WHITE, Color32::BLACK],
            (true, false, true) => &[hex(0x202020)],
            (true, false, false) => &[hex(0xf3f3f3)],
            (false, false, _) => &[],
        };
        for &b in behind {
            out.push(over(t.chrome_bg, b));
            out.push(over(t.surface_bg, b));
        }
    }
    out
}

/// The lowest contrast of `c` against any of `bgs`.
pub(crate) fn worst(c: Color32, bgs: &[Color32]) -> f32 {
    bgs.iter().map(|&b| contrast(c, b)).fold(21.0, f32::min)
}

/// `c` moved toward `toward` until it reaches `ratio` on every background (or `toward`).
fn reach(c: Color32, toward: Color32, bgs: &[Color32], ratio: f32) -> Color32 {
    (0..=40)
        .map(|i| mix(c, toward, i as f32 / 40.0))
        .find(|&x| worst(x, bgs) >= ratio)
        .unwrap_or(toward)
}

/// Makes the derived tokens readable on every background of `look`.
pub(crate) fn solve(t: &mut Theme, look: &Look) {
    let bgs = backgrounds(t, look);
    let extreme = if t.dark {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    t.muted = reach(t.muted, t.text, &bgs, TEXT);
    t.faint = reach(t.faint, t.text, &bgs, TEXT);
    t.accent = reach(t.accent, extreme, &bgs, TEXT);
    t.danger = reach(t.danger, extreme, &bgs, TEXT);
    t.warn = reach(t.warn, extreme, &bgs, TEXT);
    t.success = reach(t.success, extreme, &bgs, TEXT);
    t.compressed = reach(t.compressed, extreme, &bgs, TEXT);
    t.encrypted = reach(t.encrypted, extreme, &bgs, TEXT);
    t.stroke = reach(t.surface, t.text, &bgs, EDGE);
}

#[cfg(test)]
mod tests {
    use super::super::tokens::GlassTuning;
    use super::*;
    use crate::settings::{Density, FolderTint, GlassLevel, Palette, Wallpaper};

    fn look(palette: Palette, dark: bool) -> Look {
        Look {
            dark,
            density: Density::Compact,
            palette,
            accent: None,
            folder: FolderTint::Classic,
            opacity: 1.0,
            gloss: 0.0,
            backdrop: false,
            simple_icons: false,
            glass: GlassLevel::Off,
            wallpaper: Wallpaper::Aurora,
            tuning: GlassTuning::default(),
        }
    }

    /// Every token pair the components use, at its target (capped at what the main text gets,
    /// so a look where nothing can pass is reported once, by the text check).
    fn check(l: Look) {
        let t = Theme::build(l);
        let bgs = backgrounds(&t, &l);
        let text = worst(t.text, &bgs);
        let what = format!("{l:?}");
        assert!(text >= TEXT, "text {text:.2} in {what}");
        for (name, c, target) in [
            ("muted", t.muted, TEXT),
            ("faint", t.faint, TEXT),
            ("accent", t.accent, TEXT),
            ("danger", t.danger, TEXT),
            ("warn", t.warn, TEXT),
            ("success", t.success, TEXT),
            ("stroke", t.stroke, EDGE),
        ] {
            let got = worst(c, &bgs);
            assert!(got >= target, "{name} {got:.2} in {what}");
        }
        let on = contrast(t.on_accent(), t.accent);
        assert!(on >= TEXT, "on_accent {on:.2} in {what}");
    }

    #[test]
    fn every_palette_glass_level_backdrop_and_accent_passes() {
        let accents = [
            None,
            Some(Color32::from_rgb(255, 214, 0)),
            Some(Color32::from_rgb(255, 182, 193)),
            Some(Color32::from_rgb(16, 24, 64)),
            Some(Color32::from_rgb(0, 200, 120)),
        ];
        for p in Palette::ALL {
            for dark in [false, true] {
                for accent in accents {
                    for backdrop in [false, true] {
                        check(Look {
                            accent,
                            backdrop,
                            ..look(p, dark)
                        });
                    }
                    for glass in [GlassLevel::Subtle, GlassLevel::Balanced, GlassLevel::Strong] {
                        for wallpaper in Wallpaper::ALL {
                            let mut tuning = GlassTuning::default();
                            if let Some([tr, fr, rim, sh]) = glass.preset() {
                                tuning.transparency = tr as f32 / 100.0;
                                tuning.frost = fr as f32 / 100.0;
                                tuning.rim = rim as f32 / 100.0;
                                tuning.shadow = sh as f32 / 100.0;
                            }
                            check(Look {
                                accent,
                                glass,
                                wallpaper,
                                tuning,
                                ..look(p, dark)
                            });
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_passing_colour_is_left_alone() {
        let bgs = [Color32::WHITE];
        let ok = Color32::from_rgb(0x24, 0x28, 0x32);
        assert_eq!(reach(ok, Color32::BLACK, &bgs, TEXT), ok);
        let faint = Color32::from_rgb(0x96, 0x9d, 0xab);
        assert!(worst(reach(faint, ok, &bgs, TEXT), &bgs) >= TEXT);
    }
}
