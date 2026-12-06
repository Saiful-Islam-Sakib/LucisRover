use eframe::egui::Color32;

use crate::theme::Theme;

pub(crate) fn field_fill(t: &Theme) -> Color32 {
    if t.liquid.is_some() {
        return if t.dark {
            Color32::from_black_alpha(56)
        } else {
            Color32::from_white_alpha(120)
        };
    }
    let s = t.surface;
    let a = if t.dark { 0.55 } else { 0.8 };
    Color32::from_rgba_unmultiplied(s.r(), s.g(), s.b(), (a * 255.0) as u8)
}
