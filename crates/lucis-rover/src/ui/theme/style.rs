//! Settings resolution and egui theme/style installation.

use super::{
    accent::{system_dark, windows_accent},
    colors::hex,
    tokens::{GlassTuning, Look, Theme},
};
use crate::{
    fonts,
    settings::{Density, ThemeChoice},
};
use egui::{Color32, CornerRadius, FontId, Id, Margin, Shadow, Stroke, TextStyle, Vec2};

impl Theme {
    pub fn is_dark(choice: ThemeChoice) -> bool {
        match choice {
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
            ThemeChoice::System => system_dark(),
        }
    }

    /// The accent colour `source` gives with these settings; `None` means the color scheme's.
    pub fn accent_of(
        s: &crate::settings::Settings,
        source: crate::settings::AccentSource,
    ) -> Option<Color32> {
        use crate::settings::AccentSource;
        match source {
            AccentSource::Palette => None,
            AccentSource::Windows => windows_accent(),
            AccentSource::Custom => {
                let [r, g, b] = s.accent_color;
                Some(Color32::from_rgb(r, g, b))
            }
        }
    }

    /// The theme for the user's settings. `backdrop` says whether a Windows backdrop material
    /// is actually active (it needs Windows 11 22H2).
    pub fn resolve(s: &crate::settings::Settings, backdrop: bool) -> Self {
        use crate::settings::FileIcons;
        let dark = Self::is_dark(s.theme);
        let accent = Self::accent_of(s, s.accent);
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

    pub(super) fn style(&self, base: &egui::Style) -> egui::Style {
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
        w.inactive.bg_stroke = Stroke::new(1.0, self.stroke);
        w.inactive.fg_stroke = Stroke::new(1.0, self.text);
        w.inactive.corner_radius = r5;
        w.hovered.bg_fill = self.pressed;
        w.hovered.weak_bg_fill = self.pressed;
        w.hovered.bg_stroke = Stroke::new(1.0, self.stroke);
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
        w.open.bg_stroke = Stroke::new(1.0, self.stroke);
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
            w.inactive.bg_stroke = Stroke::new(1.0, self.stroke);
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
