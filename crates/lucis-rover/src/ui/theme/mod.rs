//! Design tokens, palettes, Windows appearance, egui style and themed artwork/compositing.
//! Reusable browsing controls live in `ui::widgets`; their old paths remain forwarding aliases.

pub(crate) use crate::ui::widgets::{
    GlassSlot, capacity_bar, command_button, group_break, icon_button, icon_button_sized,
    side_heading, side_item, vsep,
};
pub(crate) use colors::mix;
pub(crate) use glass::{glass_panel, glass_pass, glass_shapes};
pub(crate) use glyphs::{glyph, icon_font, mi, mi_glyph, paint_glyph};
pub(crate) use paint::{
    galley, gloss_fill, hover_fill, paint_file_badge, paint_folder, paint_text, sheen,
};
pub(crate) use palette::file_type_color;
pub(crate) use tokens::{Look, Theme};
pub(crate) use wallpaper::{paint_glass_sheet, paint_wallpaper, wallpaper_shade};
pub(crate) mod glass;

pub(crate) mod wallpaper;

pub(crate) mod paint;

pub(crate) mod glyphs;

pub(crate) mod space;

pub(crate) mod style;

pub(crate) mod accent;

pub(crate) mod palette;

pub(crate) mod tokens;

pub(crate) mod colors;

pub(crate) mod contrast;

pub(crate) mod segment;

pub(crate) mod status;
