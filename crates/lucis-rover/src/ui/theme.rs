//! The visual design from `design/ui-mockup.html`: light/dark palettes and compact/comfortable
//! density applied to egui's style, plus the small painted widgets the browsing UI is built from.

pub(crate) mod status;

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Galley, Id, Margin, Pos2, Rect, Response, Sense,
    Shadow, Stroke, TextStyle, Ui, Vec2,
    text::{LayoutJob, TextWrapping},
};

use crate::{
    fonts,
    settings::{Density, FolderTint, GlassLevel, Palette, ThemeChoice, Wallpaper},
};

/// Segoe MDL2 Assets code points (the full set the design uses; some are for upcoming views).
#[allow(dead_code)]
pub mod glyph {
    pub const BACK: char = '\u{E72B}';
    pub const FORWARD: char = '\u{E72A}';
    pub const UP: char = '\u{E74A}';
    pub const REFRESH: char = '\u{E72C}';
    pub const HOME: char = '\u{E80F}';
    pub const CHEVRON_RIGHT: char = '\u{E76C}';
    pub const CHEVRON_DOWN: char = '\u{E70D}';
    pub const CHEVRON_UP: char = '\u{E70E}';
    pub const CHEVRON_LEFT: char = '\u{E76B}';
    pub const DOWN: char = '\u{E74B}';
    pub const UNDO: char = '\u{E7A7}';
    pub const COMMANDS: char = '\u{E945}';
    pub const SEARCH_CONTENT: char = '\u{E71E}';
    pub const SEARCH: char = '\u{E721}';
    pub const ADD: char = '\u{E710}';
    pub const CLOSE: char = '\u{E8BB}';
    pub const CUT: char = '\u{E8C6}';
    pub const COPY: char = '\u{E8C8}';
    pub const PASTE: char = '\u{E77F}';
    pub const RENAME: char = '\u{E8AC}';
    pub const DELETE: char = '\u{E74D}';
    pub const TERMINAL: char = '\u{E756}';
    pub const SORT: char = '\u{E8CB}';
    pub const VIEW: char = '\u{E8A9}';
    pub const PANE: char = '\u{E8A0}';
    pub const MORE: char = '\u{E712}';
    pub const HISTORY: char = '\u{E81C}';
    pub const STAR: char = '\u{E734}';
    pub const STAR_FILLED: char = '\u{E735}';
    pub const DESKTOP: char = '\u{E7F4}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const DOCUMENT: char = '\u{E8A5}';
    pub const PICTURE: char = '\u{EB9F}';
    pub const MUSIC: char = '\u{E8D6}';
    pub const VIDEO: char = '\u{E714}';
    pub const DRIVE: char = '\u{EDA2}';
    pub const NETWORK: char = '\u{E968}';
    pub const USB: char = '\u{E88E}';
    pub const DISC: char = '\u{E958}';
    pub const SETTINGS: char = '\u{E713}';
    pub const CHECK: char = '\u{E73E}';
    pub const TAG: char = '\u{E8EC}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const FOLDER_FILL: char = '\u{E8D5}';
    pub const LIBRARY: char = '\u{E8F1}';
    pub const NEW_FOLDER: char = '\u{E8F4}';
    pub const LINUX: char = '\u{E756}';
    pub const PC: char = '\u{E7F8}';
    pub const EJECT: char = '\u{F847}';
    pub const SPLIT: char = '\u{E8A1}';
    pub const WARNING: char = '\u{E7BA}';
    pub const SHIELD: char = '\u{EA18}';
    pub const INFO: char = '\u{E946}';
    pub const LIST: char = '\u{E8FD}';
    pub const GRID: char = '\u{F0E2}';
    pub const COLUMNS: char = '\u{E89A}';
    pub const SHARE: char = '\u{E72D}';
    pub const ZIP: char = '\u{F012}';
    pub const STORAGE: char = '\u{EDA2}';
    pub const FILTER: char = '\u{E71C}';
    pub const PIN: char = '\u{E718}';
    pub const UNPIN: char = '\u{E77A}';
    pub const FREQUENT: char = '\u{E8D0}';
    pub const SELECT_ALL: char = '\u{E8B3}';
    pub const OPEN: char = '\u{E8E5}';
    pub const PROPERTIES: char = '\u{E946}';
    pub const SERVER: char = '\u{E977}';
    pub const GLOBE: char = '\u{E774}';
    pub const MAP_DRIVE: char = '\u{E8CE}';
    pub const DISCONNECT: char = '\u{E8CD}';
    pub const SIGN_IN: char = '\u{E8D7}';
    pub const COMPARE: char = '\u{E8AB}';
    pub const SYNC: char = '\u{E895}';
    pub const SWAP: char = '\u{E8AB}';
    pub const CLOUD: char = '\u{E753}';
    pub const PLUGIN: char = '\u{EA86}';
    pub const CODE: char = '\u{E943}';
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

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

/// Seed colors for a palette; the rest are derived.
struct Seeds {
    canvas: u32,
    chrome: u32,
    surface: u32,
    text: u32,
    accent: u32,
}

fn seeds(p: Palette, dark: bool) -> Option<Seeds> {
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

/// Linear blend from `a` to `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

fn luminance(c: Color32) -> f32 {
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
}

/// Lightens (dark theme) or darkens (light theme) an accent until it reads well as text.
pub fn readable_accent(c: Color32, dark: bool) -> Color32 {
    let (target, toward) = if dark {
        (0.30, Color32::WHITE)
    } else {
        (0.20, Color32::BLACK)
    };
    let ok = |c: Color32| {
        if dark {
            luminance(c) >= target
        } else {
            luminance(c) <= target
        }
    };
    let mut t = 0.0;
    let mut out = c;
    while !ok(out) && t < 1.0 {
        t += 0.05;
        out = mix(c, toward, t);
    }
    out
}

/// The Windows accent color (DWM `AccentColor`, stored as 0xAABBGGRR).
pub fn windows_accent() -> Option<Color32> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut v: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\DWM"),
            w!("AccentColor"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut v).cast()),
            Some(&mut size),
        )
    };
    ok.is_ok()
        .then(|| Color32::from_rgb(v as u8, (v >> 8) as u8, (v >> 16) as u8))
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
        t
    }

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
                compressed: hex(0x1f5fd1),
                encrypted: hex(0x2e7d32),
                row,
                side_row,
                sidebar,
                font,
            }
        }
    }

    pub fn is_dark(choice: ThemeChoice) -> bool {
        match choice {
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
            ThemeChoice::System => system_dark(),
        }
    }

    /// The theme for the user's settings. `backdrop` says whether a Windows backdrop material
    /// is actually active (it needs Windows 11 22H2).
    pub fn resolve(s: &crate::settings::Settings, backdrop: bool) -> Self {
        use crate::settings::{AccentSource, FileIcons};
        let dark = Self::is_dark(s.theme);
        let accent = match s.accent {
            AccentSource::Palette => None,
            AccentSource::Windows => windows_accent(),
            AccentSource::Custom => {
                let [r, g, b] = s.accent_color;
                Some(Color32::from_rgb(r, g, b))
            }
        };
        Self::build(Look {
            dark,
            density: s.density,
            palette: s.palette,
            accent,
            folder: s.folder_tint,
            opacity: s.opacity as f32 / 100.0,
            gloss: s.gloss as f32 / 100.0,
            backdrop,
            simple_icons: s.file_icons == FileIcons::Simple,
            glass: s.glass,
            wallpaper: s.wallpaper,
            tuning: GlassTuning::from_settings(s),
        })
    }

    /// The theme installed by [`Theme::install`] (light compact before that).
    pub fn get(ctx: &egui::Context) -> Self {
        ctx.data(|d| d.get_temp(Id::unique("lucis-rover-theme")))
            .unwrap_or_else(|| Self::new(false, Density::Compact))
    }

    /// Text on an accent-filled background.
    pub fn on_accent(&self) -> Color32 {
        if self.dark {
            hex(0x0f1520)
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

    pub fn install(self, ctx: &egui::Context) {
        let which = if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        let style = self.style(&ctx.style_of(which));
        ctx.set_theme(which);
        ctx.set_style_of(which, style);
        ctx.data_mut(|d| d.insert_temp(Id::unique("lucis-rover-theme"), self));
    }

    fn style(&self, base: &egui::Style) -> egui::Style {
        let mut s = base.clone();
        let mut v = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        let liquid = self.liquid.is_some();
        let ctrl = self.round(5.0, 99.0) as u8;
        let card = self.card_radius() as u8;
        let r5 = CornerRadius::same(ctrl);
        v.panel_fill = self.surface;
        v.window_fill = self.glass_fill();
        v.extreme_bg_color = self.surface;
        v.text_edit_bg_color = Some(self.surface);
        v.faint_bg_color = self.hover;
        v.window_stroke = Stroke::new(1.0, self.line);
        v.window_corner_radius = CornerRadius::same(card);
        v.menu_corner_radius = CornerRadius::same(if liquid { card } else { 7 });
        let depth = self.liquid.map_or(1.0, |l| 0.3 + 1.4 * l.shadow);
        let shadow = ((if self.dark { 120.0 } else { 38.0 }) * depth).min(255.0) as u8;
        v.window_shadow = Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(shadow),
        };
        v.popup_shadow = Shadow {
            offset: [0, 4],
            blur: 14,
            spread: 0,
            color: Color32::from_black_alpha(shadow),
        };
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Circle;
        v.hyperlink_color = self.accent;
        v.warn_fg_color = self.warn;
        v.error_fg_color = self.danger;
        v.weak_text_color = Some(self.muted);
        v.selection.bg_fill = if self.dark {
            hex(0x35507a)
        } else {
            hex(0xc9dcf7)
        };
        v.selection.stroke = Stroke::new(1.0, self.accent);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = self.surface;
        w.noninteractive.weak_bg_fill = self.chrome;
        w.noninteractive.bg_stroke = Stroke::new(1.0, self.line);
        w.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
        w.noninteractive.corner_radius = r5;
        w.inactive.bg_fill = self.chrome;
        w.inactive.weak_bg_fill = self.chrome;
        w.inactive.bg_stroke = Stroke::new(1.0, self.line);
        w.inactive.fg_stroke = Stroke::new(1.0, self.text);
        w.inactive.corner_radius = r5;
        w.hovered.bg_fill = self.pressed;
        w.hovered.weak_bg_fill = self.pressed;
        w.hovered.bg_stroke = Stroke::new(1.0, self.faint);
        w.hovered.fg_stroke = Stroke::new(1.5, self.text);
        w.hovered.corner_radius = r5;
        w.hovered.expansion = 0.0;
        w.active.bg_fill = self.accent_soft;
        w.active.weak_bg_fill = self.accent_soft;
        w.active.bg_stroke = Stroke::new(1.0, self.accent);
        w.active.fg_stroke = Stroke::new(2.0, self.text);
        w.active.corner_radius = r5;
        w.active.expansion = 0.0;
        w.open.bg_fill = self.hover;
        w.open.weak_bg_fill = self.hover;
        w.open.bg_stroke = Stroke::new(1.0, self.line);
        w.open.fg_stroke = Stroke::new(1.0, self.text);
        w.open.corner_radius = r5;
        if liquid {
            // Fields sink into the glass; buttons are frosted chips on it.
            let (field, chip) = if self.dark {
                (Color32::from_black_alpha(56), Color32::from_white_alpha(16))
            } else {
                (
                    Color32::from_white_alpha(120),
                    Color32::from_white_alpha(140),
                )
            };
            v.extreme_bg_color = field;
            v.text_edit_bg_color = Some(field);
            let w = &mut v.widgets;
            w.inactive.bg_fill = chip;
            w.inactive.weak_bg_fill = chip;
            w.inactive.bg_stroke = Stroke::new(1.0, self.line);
            w.noninteractive.bg_fill = field;
        }
        s.visuals = v;

        let prop = egui::FontFamily::Proportional;
        s.text_styles = [
            (TextStyle::Small, FontId::new(self.small(), prop.clone())),
            (TextStyle::Body, FontId::new(self.font, prop.clone())),
            (TextStyle::Button, FontId::new(self.label(), prop.clone())),
            (TextStyle::Heading, FontId::new(20.0, fonts::semibold())),
            (
                TextStyle::Monospace,
                FontId::new(self.font - 1.0, egui::FontFamily::Monospace),
            ),
        ]
        .into();
        let sp = &mut s.spacing;
        sp.item_spacing = Vec2::new(8.0, 6.0);
        sp.button_padding = Vec2::new(10.0, 5.0);
        sp.interact_size.y = if self.font > 14.0 { 30.0 } else { 26.0 };
        sp.menu_margin = Margin::same(6);
        sp.window_margin = Margin::same(16);
        sp.icon_width = 16.0;
        sp.icon_width_inner = 9.0;
        sp.icon_spacing = 7.0;
        sp.combo_height = 320.0;
        s.interaction.selectable_labels = false;
        s
    }
}

/// Windows' "Choose your app mode" setting.
pub fn system_dark() -> bool {
    use windows::{
        Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        core::w,
    };
    let mut value = 1u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the out-pointers reference live locals of the declared size.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_ok() && value == 0
}

// ---- painting helpers -----------------------------------------------------------------

/// The icon shown next to a context-menu command, chosen by its label.
pub fn menu_glyph(label: &str) -> Option<char> {
    let l = label
        .trim_start_matches(['⏏', '⟳', ' '])
        .to_ascii_lowercase();
    let starts = |p: &str| l.starts_with(p);
    Some(match () {
        _ if starts("open terminal") => glyph::TERMINAL,
        _ if starts("checksums") => glyph::SHIELD,
        _ if starts("save search") => glyph::SEARCH,
        _ if starts("add to basket") => glyph::DOWNLOAD,
        _ if starts("copy basket") => glyph::COPY,
        _ if starts("move basket") => glyph::CUT,
        _ if l == "tags" || starts("new tag") || starts("show tagged") => glyph::TAG,
        _ if starts("open in new tab") || starts("new tab") => glyph::ADD,
        _ if starts("open in other pane") || starts("other pane") => glyph::SPLIT,
        _ if starts("open containing") || starts("show in windows explorer") => glyph::FOLDER,
        _ if starts("open") => glyph::OPEN,
        _ if starts("browse zip") || starts("extract") || starts("compress") => glyph::ZIP,
        _ if starts("bookmark") || starts("add bookmark") || starts("edit bookmark") => glyph::STAR,
        _ if starts("pin") => glyph::PIN,
        _ if starts("unpin") || starts("remove") => glyph::UNPIN,
        _ if starts("mount") => glyph::DISC,
        _ if starts("eject") => glyph::EJECT,
        _ if starts("copy path") || starts("create link") || starts("paste as link") => '\u{E71B}',
        _ if starts("move to recycle") || starts("delete") => glyph::DELETE,
        _ if starts("move to other") => '\u{E8DE}',
        _ if starts("move up") || l == "up" || starts("go back") => glyph::UP,
        _ if starts("move down") => '\u{E74B}',
        _ if starts("compare") => glyph::COMPARE,
        _ if starts("sync") => glyph::SYNC,
        _ if starts("copy") || starts("duplicate") || starts("find duplicate") => glyph::COPY,
        _ if starts("cut") => glyph::CUT,
        _ if starts("paste") => glyph::PASTE,
        _ if starts("rename") || starts("batch rename") || starts("edit") => glyph::RENAME,
        _ if starts("undo") => '\u{E7A7}',
        _ if starts("new folder") => glyph::NEW_FOLDER,
        _ if starts("select all") => glyph::SELECT_ALL,
        _ if starts("refresh") || starts("rescan") || starts("retry") || starts("try again") => {
            glyph::REFRESH
        }
        _ if starts("properties") || starts("windows properties") => glyph::PROPERTIES,
        _ if starts("show more") => '\u{E8A7}',
        _ if l == "more" => glyph::MORE,
        _ if l == "view" => glyph::VIEW,
        _ if starts("sort") => glyph::SORT,
        _ if starts("group") => glyph::LIST,
        _ if starts("clear") => '\u{E894}',
        _ if starts("close") => glyph::CLOSE,
        _ if starts("map network") => glyph::MAP_DRIVE,
        _ if starts("disconnect") => glyph::DISCONNECT,
        _ if starts("sign in") || starts("connect") => glyph::SIGN_IN,
        _ if starts("add network") || starts("save as network") => glyph::NETWORK,
        _ if starts("add cloud") => glyph::CLOUD,
        _ if l == "cancel" => glyph::CLOSE,
        _ if starts("save search") || starts("search") => glyph::SEARCH,
        _ if starts("storage") => glyph::STORAGE,
        _ if starts("settings") => glyph::SETTINGS,
        _ if starts("details pane") => glyph::PANE,
        _ if starts("go to") || starts("command palette") => '\u{E8A7}',
        _ if starts("expand") => glyph::CHEVRON_DOWN,
        _ if starts("collapse") => glyph::CHEVRON_UP,
        _ => return None,
    })
}

/// A context-menu label with its icon in a fixed gutter, so labels line up with or without one.
pub fn mi<'a>(label: impl Into<String>) -> egui::Atoms<'a> {
    let label: String = label.into();
    let g = menu_glyph(&label);
    let icon = egui::Atom::paint(Vec2::splat(16.0), move |ui, a| {
        if let Some(g) = g {
            paint_glyph(ui, a.rect.center(), g, 14.0, a.fallback_text_color);
        }
    });
    egui::IntoAtoms::into_atoms((icon, label))
}
/// A context-menu label with a chosen icon (plugin actions bring their own).
pub fn mi_glyph<'a>(label: impl Into<String>, g: char) -> egui::Atoms<'a> {
    let label: String = label.into();
    let icon = egui::Atom::paint(Vec2::splat(16.0), move |ui, a| {
        paint_glyph(ui, a.rect.center(), g, 14.0, a.fallback_text_color);
    });
    egui::IntoAtoms::into_atoms((icon, label))
}

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, fonts::icons())
}

pub fn paint_glyph(ui: &Ui, center: Pos2, g: char, size: f32, color: Color32) {
    if g == glyph::FOLDER_FILL {
        paint_folder_glyph(ui, center, size, color);
        return;
    }
    ui.painter()
        .text(center, Align2::CENTER_CENTER, g, icon_font(size), color);
}

/// A filled folder drawn as shapes: the font's folder glyph is too narrow at small sizes.
fn paint_folder_glyph(ui: &Ui, center: Pos2, size: f32, color: Color32) {
    let w = size * 1.1;
    let h = w * 0.78;
    let r = Rect::from_center_size(center, Vec2::new(w, h));
    let rad = (w * 0.1).clamp(1.5, 3.0);
    let k = |c: u8| (c as f32 * 0.75) as u8;
    let back = Color32::from_rgb(k(color.r()), k(color.g()), k(color.b()));
    let tab = Rect::from_min_size(r.min, Vec2::new(w * 0.42, h * 0.3));
    ui.painter().rect_filled(tab, rad, back);
    let body_back = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.12), r.max);
    ui.painter().rect_filled(body_back, rad, back);
    let front = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.26), r.max);
    ui.painter().rect_filled(front, rad, color);
}

/// Single-line text, truncated with an ellipsis to `max_width`.
pub fn galley(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(0.0));
    ui.painter().layout_job(job)
}

/// Paints truncated text vertically centered in `rect`, left or right aligned.
pub fn paint_text(
    ui: &Ui,
    rect: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    right: bool,
) -> bool {
    let g = galley(ui, text, font, color, rect.width());
    let elided = g.elided;
    let x = if right {
        rect.right() - g.size().x
    } else {
        rect.left()
    };
    let pos = Pos2::new(x, rect.center().y - g.size().y / 2.0);
    ui.painter().galley(pos, g, color);
    elided
}

/// Hover/press highlight; a pill in the Liquid Glass look.
pub(crate) fn hover_fill(ui: &Ui, rect: Rect, resp: &Response, t: &Theme, radius: u8) {
    let r = t.round(radius as f32, rect.height());
    if resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, r, t.pressed);
    } else if resp.hovered() {
        gloss_fill(ui.painter(), rect, r, t.hover, t);
    }
}

/// Fills `rect` with `color` and lays the glossy [`sheen`] over it.
pub(crate) fn gloss_fill(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    color: Color32,
    t: &Theme,
) {
    painter.rect_filled(rect, radius, color);
    sheen(painter, rect, radius, t, 1.0, true);
}

/// Glass-like gloss: a soft light that fades out from the top edge to below the middle, a faint
/// shade toward the bottom, and a thin bright rim along the top. Scaled by the Gloss setting
/// (`t.gloss`) and `weight`; nothing is painted when gloss is off. Without `shade` the bottom
/// stays untouched (for shapes that join a surface below, like the active tab).
pub(crate) fn sheen(
    painter: &egui::Painter,
    rect: Rect,
    radius: f32,
    t: &Theme,
    weight: f32,
    shade_bottom: bool,
) {
    for s in sheen_shapes(rect, radius, t, weight, shade_bottom) {
        painter.add(s);
    }
}

/// The shapes [`sheen`] paints; empty when gloss is off.
fn sheen_shapes(
    rect: Rect,
    radius: f32,
    t: &Theme,
    weight: f32,
    shade_bottom: bool,
) -> Vec<egui::Shape> {
    let k = t.gloss * weight;
    if k <= 0.0 || rect.height() < 4.0 {
        return Vec::new();
    }
    let (light, shade) = if t.dark { (0.13, 0.10) } else { (0.75, 0.035) };
    let mut points = Vec::new();
    egui::epaint::tessellator::path::rounded_rectangle(
        &mut points,
        egui::epaint::RoundedRect::new(rect, radius),
    );
    let mut path = egui::epaint::tessellator::Path::default();
    path.add_line_loop(&points);
    let mut mesh = egui::Mesh::default();
    path.fill(1.0, Color32::WHITE, &mut mesh);
    for v in &mut mesh.vertices {
        // Vertex color is premultiplied white with the feathering alpha.
        let edge = v.color.a() as f32 / 255.0;
        let y = ((v.pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        let lit = light * k * (1.0 - y / 0.6).max(0.0).powf(1.6);
        let dark = if shade_bottom {
            shade * k * ((y - 0.55) / 0.45).max(0.0)
        } else {
            0.0
        };
        v.color = if lit > 0.0 {
            Color32::from_white_alpha((lit * edge * 255.0) as u8)
        } else {
            Color32::from_black_alpha((dark * edge * 255.0) as u8)
        };
    }
    let rim = Color32::from_white_alpha(((if t.dark { 0.10 } else { 0.6 }) * k * 255.0) as u8);
    let inset = radius.min(rect.width() / 2.0);
    vec![
        egui::Shape::mesh(mesh),
        egui::Shape::hline(
            rect.left() + inset..=rect.right() - inset,
            rect.top() + 0.5,
            Stroke::new(1.0, rim),
        ),
    ]
}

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
// ---- Liquid Glass ---------------------------------------------------------------------

/// Soft color blobs of a wallpaper: (center x, center y, radius x, radius y, color), all
/// relative to the window, painted over `base` in reverse order (the first is on top).
type Blob = (f32, f32, f32, f32, u32);

fn wallpaper_spec(w: Wallpaper, dark: bool) -> (u32, &'static [Blob]) {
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

fn outline(rect: Rect, radius: f32) -> Vec<Pos2> {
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
fn rim_mesh(rect: Rect, radius: f32, strength: f32, dark: bool) -> egui::Shape {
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
fn glass_fill_mesh(rect: Rect, radius: f32, fill: Color32, frost: f32, glow: f32) -> egui::Shape {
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

/// Paints a glass pill behind a horizontal group laid out later (left-to-right or
/// right-to-left): reserve a slot with [`GlassSlot::begin`], add the widgets, then call
/// [`GlassSlot::end_pill`]. Does nothing in the classic look.
pub(crate) struct GlassSlot {
    idx: egui::layers::ShapeIdx,
    edge: f32,
    pad: f32,
}

impl GlassSlot {
    pub(crate) fn begin(ui: &mut Ui) -> Self {
        let liquid = Theme::get(ui.ctx()).liquid.is_some();
        let idx = ui.painter().add(egui::Shape::Noop);
        let edge = if rtl(ui) {
            ui.cursor().right()
        } else {
            ui.cursor().left()
        };
        let pad = if liquid { 3.0 } else { 0.0 };
        ui.add_space(pad);
        Self { idx, edge, pad }
    }

    /// Ends the group at the cursor and paints a pill of height `h` behind it.
    pub(crate) fn end_pill(&self, ui: &mut Ui, h: f32, weight: f32) -> Rect {
        let t = Theme::get(ui.ctx());
        ui.add_space(self.pad);
        let gap = ui.spacing().item_spacing.x;
        let (a, b) = if rtl(ui) {
            (ui.cursor().right() + gap, self.edge)
        } else {
            (self.edge, ui.cursor().left() - gap)
        };
        let y = ui.max_rect().center().y;
        let rect = Rect::from_x_y_ranges(a..=b, y - h / 2.0..=y + h / 2.0);
        ui.painter().set(
            self.idx,
            egui::Shape::Vec(glass_shapes(rect, t.card_radius().min(h / 2.0), &t, weight)),
        );
        rect
    }
}

fn rtl(ui: &Ui) -> bool {
    ui.layout().main_dir() == egui::Direction::RightToLeft
}

/// Separates command groups: a divider in the classic look; with Liquid Glass, ends the
/// current pill and starts the next one.
pub(crate) fn group_break(ui: &mut Ui, slot: &mut GlassSlot, h: f32) {
    if Theme::get(ui.ctx()).liquid.is_some() {
        slot.end_pill(ui, h, 1.1);
        ui.add_space(4.0);
        *slot = GlassSlot::begin(ui);
    } else {
        vsep(ui);
    }
}
/// A 32 × 32 borderless icon button (navigation row, command strip).
pub fn icon_button(ui: &mut Ui, g: char, enabled: bool) -> Response {
    icon_button_sized(ui, g, enabled, 32.0, 16.0)
}

pub fn icon_button_sized(ui: &mut Ui, g: char, enabled: bool, side: f32, size: f32) -> Response {
    let t = Theme::get(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), sense);
    if enabled {
        hover_fill(ui, rect, &resp, &t, 5);
    }
    let color = if enabled {
        t.text
    } else {
        t.faint.gamma_multiply(0.6)
    };
    paint_glyph(ui, rect.center(), g, size, color);
    resp
}

/// A borderless command with an optional icon, label and drop-down chevron.
pub fn command_button(
    ui: &mut Ui,
    g: Option<char>,
    label: &str,
    chevron: bool,
    on: bool,
    enabled: bool,
) -> Response {
    let t = Theme::get(ui.ctx());
    let font = FontId::proportional(t.label());
    let text_color = if !enabled {
        t.faint.gamma_multiply(0.6)
    } else if on {
        t.accent
    } else {
        t.text
    };
    let lab = galley(ui, label, font, text_color, f32::INFINITY);
    let mut w = 20.0 + lab.size().x;
    if g.is_some() {
        w += 16.0 + if label.is_empty() { 0.0 } else { 7.0 };
    }
    if chevron {
        w += 15.0;
    }
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 31.0), sense);
    if on {
        gloss_fill(ui.painter(), rect, t.round(5.0, 31.0), t.accent_soft, &t);
    } else if enabled {
        hover_fill(ui, rect, &resp, &t, 5);
    }
    let mut x = rect.left() + 10.0;
    if let Some(g) = g {
        paint_glyph(ui, Pos2::new(x + 8.0, rect.center().y), g, 15.0, text_color);
        x += 16.0 + 7.0;
    }
    let y = rect.center().y - lab.size().y / 2.0;
    let lw = lab.size().x;
    ui.painter().galley(Pos2::new(x, y), lab, text_color);
    if chevron {
        paint_glyph(
            ui,
            Pos2::new(x + lw + 11.0, rect.center().y + 1.0),
            glyph::CHEVRON_DOWN,
            8.0,
            t.muted,
        );
    }
    resp
}

/// A thin vertical divider between command groups.
pub fn vsep(ui: &mut Ui) {
    let t = Theme::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(15.0, 19.0), Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), Stroke::new(1.0, t.line));
}

/// A sidebar row: icon, label, optional right-aligned badge; the active row gets the accent bar.
pub fn side_item(ui: &mut Ui, g: char, label: &str, active: bool, badge: Option<&str>) -> Response {
    let t = Theme::get(ui.ctx());
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), t.side_row), Sense::click());
    let painter = ui.painter();
    if t.liquid.is_some() && active {
        gloss_fill(painter, rect, 10.0, t.selected, &t);
    } else if active {
        gloss_fill(painter, rect, 5.0, t.accent_soft, &t);
        let bar = Rect::from_center_size(
            Pos2::new(rect.left() + 1.5, rect.center().y),
            Vec2::new(3.0, 17.0),
        );
        painter.rect_filled(bar, 2, t.accent);
    } else if t.liquid.is_some() {
        hover_fill(ui, rect, &resp, &t, 10);
    } else {
        hover_fill(ui, rect, &resp, &t, 5);
    }
    let (fg, ic) = if active {
        (t.accent, t.accent)
    } else {
        (t.text, t.muted)
    };
    paint_glyph(
        ui,
        Pos2::new(rect.left() + 20.0, rect.center().y),
        g,
        16.0,
        ic,
    );
    let mut right = rect.right() - 10.0;
    if let Some(b) = badge {
        let bg = galley(ui, b, FontId::proportional(t.small() - 0.5), t.muted, 90.0);
        right -= bg.size().x;
        let pos = Pos2::new(right, rect.center().y - bg.size().y / 2.0);
        ui.painter().galley(pos, bg, t.muted);
        right -= 8.0;
    }
    let text_rect = Rect::from_x_y_ranges(rect.left() + 40.0..=right, rect.y_range());
    let elided = paint_text(
        ui,
        text_rect,
        label,
        FontId::proportional(t.font - 0.5),
        fg,
        false,
    );
    if elided {
        resp.on_hover_text(label)
    } else {
        resp
    }
}

/// A collapsible sidebar section heading; returns whether the section is open.
pub fn side_heading(ui: &mut Ui, label: &str) -> bool {
    let t = Theme::get(ui.ctx());
    let id = Id::unique(("side-heading", label));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    ui.add_space(14.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
    let color = if resp.hovered() { t.text } else { t.muted };
    paint_text(
        ui,
        Rect::from_x_y_ranges(rect.left() + 12.0..=rect.right() - 30.0, rect.y_range()),
        label,
        FontId::new(t.small(), fonts::semibold()),
        color,
        false,
    );
    paint_glyph(
        ui,
        Pos2::new(rect.right() - 16.0, rect.center().y),
        if open {
            glyph::CHEVRON_DOWN
        } else {
            glyph::CHEVRON_RIGHT
        },
        9.0,
        t.faint,
    );
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    ui.add_space(2.0);
    open
}

/// A 3 px capacity bar like the mockup's drive rows.
pub fn capacity_bar(ui: &mut Ui, used: f32, indent: f32) {
    let t = Theme::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 7.0), Sense::hover());
    let bar = Rect::from_x_y_ranges(
        rect.left() + indent..=rect.right() - 12.0,
        rect.center().y - 1.5..=rect.center().y + 1.5,
    );
    ui.painter().rect_filled(bar, 2, t.line);
    let mut fill = bar;
    fill.set_width(bar.width() * used.clamp(0.0, 1.0));
    let color = if used > 0.9 {
        t.danger
    } else {
        t.muted.gamma_multiply(0.8)
    };
    ui.painter().rect_filled(fill, 2, color);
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

/// Fallback artwork for files before (or without) the shell's icon: a small page with the
/// extension, tinted by file category.
pub fn paint_file_badge(ui: &Ui, rect: Rect, ext: &str, t: &Theme) {
    let color = file_type_color(ext, t);
    let h = rect.height() * 0.92;
    let page = Rect::from_center_size(rect.center(), Vec2::new(h * 0.76, h));
    let fold = (h * 0.26).round();
    let (l, r, top, b) = (page.left(), page.right(), page.top(), page.bottom());
    let outline = vec![
        Pos2::new(l, top),
        Pos2::new(r - fold, top),
        Pos2::new(r, top + fold),
        Pos2::new(r, b),
        Pos2::new(l, b),
    ];
    let paper = if t.dark {
        hex(0x2b2f36)
    } else {
        Color32::WHITE
    };
    let edge = if t.dark { hex(0x5a606a) } else { hex(0xb9bec6) };
    ui.painter().add(egui::Shape::convex_polygon(
        outline,
        paper,
        Stroke::new(1.0, edge),
    ));
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(r - fold, top),
            Pos2::new(r - fold, top + fold),
            Pos2::new(r, top + fold),
        ],
        edge.gamma_multiply(0.45),
        Stroke::new(1.0, edge),
    ));
    let label: String = ext.chars().take(4).collect::<String>().to_uppercase();
    if !label.is_empty() {
        let fit = page.width() * 0.86 / (label.chars().count() as f32 * 0.66);
        let size = (rect.height() * 0.26).min(fit).clamp(6.0, 15.0);
        ui.painter().text(
            page.center() + Vec2::new(0.0, h * 0.1),
            Align2::CENTER_CENTER,
            label,
            FontId::new(size, fonts::semibold()),
            color,
        );
    } else {
        paint_glyph(
            ui,
            page.center(),
            glyph::DOCUMENT,
            rect.height() * 0.5,
            color,
        );
    }
}

/// Fallback folder artwork: the filled MDL2 folder in the theme's folder color.
pub fn paint_folder(ui: &Ui, rect: Rect, t: &Theme) {
    let w = rect.height().min(rect.width()) * 0.98;
    let h = w * 0.78;
    let r = Rect::from_center_size(rect.center(), Vec2::new(w, h));
    let rad = (w * 0.08).clamp(1.5, 4.0);
    let back = t.folder.gamma_multiply(if t.dark { 0.7 } else { 0.82 });
    let back = Color32::from_rgb(back.r(), back.g(), back.b());
    // Back sheet with the tab.
    let tab = Rect::from_min_size(r.min, Vec2::new(w * 0.42, h * 0.3));
    ui.painter().rect_filled(tab, rad, back);
    let body_back = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.12), r.max);
    ui.painter().rect_filled(body_back, rad, back);
    // Front sheet.
    let front = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.26), r.max);
    ui.painter().rect_filled(front, rad, t.folder);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_are_adjusted_for_contrast() {
        let gray = Color32::from_rgb(0x4c, 0x4a, 0x48);
        assert!(luminance(readable_accent(gray, true)) >= 0.30);
        let yellow = Color32::from_rgb(0xff, 0xee, 0x00);
        assert!(luminance(readable_accent(yellow, false)) <= 0.20);
        // Already readable colors are left alone.
        let blue = Color32::from_rgb(0x8b, 0xba, 0xff);
        assert_eq!(readable_accent(blue, true), blue);
    }
}
