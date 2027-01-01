//! Theme, appearance and material tokens.

use super::colors::{hex, mix};
use crate::settings::{Density, FolderTint, GlassLevel, Palette, Wallpaper};
use egui::Color32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub canvas: Color32,
    pub chrome: Color32,
    pub surface: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub line: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub selected: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub folder: Color32,
    pub danger: Color32,
    pub warn: Color32,
    pub success: Color32,
    /// Edges of fields, buttons, cards and progress tracks (3:1); `line` is for dividers.
    pub stroke: Color32,
    pub compressed: Color32,
    pub encrypted: Color32,
    /// Details-view row height.
    pub row: f32,
    pub side_row: f32,
    pub sidebar: f32,
    pub font: f32,
    /// Main-window panel backgrounds; translucent with a backdrop or reduced opacity. Cards keep
    /// the opaque `chrome`/`surface`; floating surfaces use [`Theme::glass_fill`].
    pub chrome_bg: Color32,
    pub surface_bg: Color32,
    /// Built-in art instead of Windows' file icons.
    pub simple_icons: bool,
    /// Strength of the glossy sheen, 0 (matte) – 1.
    pub gloss: f32,
    /// Liquid Glass look (floating translucent panels over a wallpaper); `None` is classic.
    pub liquid: Option<Liquid>,
}

/// Liquid Glass material parameters, from the Glass settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Liquid {
    /// Panel fill: smoky dark glass in the dark theme, milky white in the light one, pulled
    /// toward the tint color in Tinted mode.
    pub fill: Color32,
    /// Milky haze over the fill (alpha, 0–1); egui can't blur, so frost is a soft whitening.
    pub frost: f32,
    /// Strength of the specular rim and top glow.
    pub rim: f32,
    /// Panel shadow depth, 0–1.
    pub shadow: f32,
    /// Opacity of menus, popups and dialogs (they float over busy content).
    pub popup: f32,
    /// Corner radius of cards and panels; controls use half (Windows 11: 8 / 4).
    pub radius: f32,
    pub wallpaper: Wallpaper,
    /// Wallpaper brightness, 1 = as designed.
    pub brightness: f32,
    /// Tinted mode: (color, strength 0–1).
    pub tint: Option<(Color32, f32)>,
}

/// The adjustable Liquid Glass material (Settings › Appearance), all 0–1 unless noted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassTuning {
    pub transparency: f32,
    pub frost: f32,
    pub rim: f32,
    pub shadow: f32,
    /// 0.3–1.5.
    pub brightness: f32,
    pub tint: Option<(Color32, f32)>,
    pub radius: f32,
}

impl Default for GlassTuning {
    fn default() -> Self {
        Self {
            transparency: 0.55,
            frost: 0.4,
            rim: 0.55,
            shadow: 0.45,
            brightness: 1.0,
            tint: None,
            radius: 8.0,
        }
    }
}

impl GlassTuning {
    pub fn from_settings(s: &crate::settings::Settings) -> Self {
        let pct = |v: u8| v as f32 / 100.0;
        let [r, g, b] = s.glass_tint;
        Self {
            transparency: pct(s.glass_transparency),
            frost: pct(s.glass_frost),
            rim: pct(s.glass_rim),
            shadow: pct(s.glass_shadow),
            brightness: pct(s.wallpaper_brightness),
            tint: s
                .glass_tinted
                .then(|| (Color32::from_rgb(r, g, b), pct(s.glass_tint_strength))),
            radius: s.corner_radius as f32,
        }
    }
}

/// Everything the theme is built from (see [`Theme::build`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub dark: bool,
    pub density: Density,
    pub palette: Palette,
    /// Overrides the palette accent.
    pub accent: Option<Color32>,
    pub folder: FolderTint,
    /// Background opacity, 0.5–1.
    pub opacity: f32,
    /// Glossy sheen strength, 0–1.
    pub gloss: f32,
    /// A Windows backdrop material shows through the frame.
    pub backdrop: bool,
    pub simple_icons: bool,
    pub glass: GlassLevel,
    pub wallpaper: Wallpaper,
    pub tuning: GlassTuning,
}

impl Theme {
    /// Corner radius for an interactive item (button, field, row): half the card radius in
    /// Liquid Glass (Windows 11 uses 4 px), `classic` otherwise.
    pub fn round(&self, classic: f32, h: f32) -> f32 {
        match self.liquid {
            Some(l) => (l.radius / 2.0).round().min(h / 2.0),
            None => classic,
        }
    }

    /// Corner radius of cards, panels, popups and dialogs (Windows 11 uses 8 px).
    pub fn card_radius(&self) -> f32 {
        self.liquid.map_or(8.0, |l| l.radius)
    }

    /// Background of a settings row or inner card: an overlay on glass, `canvas` otherwise.
    pub fn card_fill(&self) -> Color32 {
        match self.liquid {
            Some(_) if self.dark => Color32::from_white_alpha(10),
            Some(_) => Color32::from_white_alpha(110),
            None => self.canvas,
        }
    }

    /// Text on an accent-filled background.
    pub fn on_accent(&self) -> Color32 {
        self.on_fill(self.accent)
    }

    /// Text on a filled background (accent, danger): dark ink or white, whichever reads better.
    pub fn on_fill(&self, fill: Color32) -> Color32 {
        let ink = hex(0x0f1520);
        if super::colors::contrast(ink, fill) > super::colors::contrast(Color32::WHITE, fill) {
            ink
        } else {
            Color32::WHITE
        }
    }

    /// Fill of floating surfaces: the surface color, made translucent by the Gloss setting
    /// (opaque at 0 %, 20 % see-through at 100 %; egui can't blur what's behind).
    pub fn glass_fill(&self) -> Color32 {
        let (a, s) = match self.liquid {
            Some(l) => (
                l.popup,
                match l.tint {
                    Some((c, k)) => mix(self.surface, c, 0.3 * k),
                    None => self.surface,
                },
            ),
            None => (1.0 - 0.2 * self.gloss, self.surface),
        };
        Color32::from_rgba_unmultiplied(s.r(), s.g(), s.b(), (a * 255.0).round() as u8)
    }

    pub fn small(&self) -> f32 {
        (self.font - 3.0).max(10.0)
    }

    pub fn label(&self) -> f32 {
        self.font - 1.5
    }
}
