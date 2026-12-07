use eframe::egui::Color32;

use super::Theme;

fn rgb(theme: &Theme, dark: u32, light: u32) -> Color32 {
    let value = if theme.dark { dark } else { light };
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

pub(crate) fn green(theme: &Theme) -> Color32 {
    rgb(theme, 0x73C991, 0x107C10)
}

pub(crate) fn red(theme: &Theme) -> Color32 {
    rgb(theme, 0xF47067, 0xC42B1C)
}

pub(crate) fn amber(theme: &Theme) -> Color32 {
    rgb(theme, 0xE2C08D, 0x895503)
}

pub(crate) fn blue(theme: &Theme) -> Color32 {
    rgb(theme, 0x6CB6FF, 0x0062C4)
}
