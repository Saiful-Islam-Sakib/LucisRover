//! Browsing metrics and per-mode tile geometry.

use crate::{settings::ViewMode, theme::Theme};

pub(super) const HEADER_H: f32 = 32.0;

pub(super) const PAD_X: f32 = 16.0;

pub(super) const ROW_PAD: f32 = 12.0;

pub(super) const MIN_NAME: f32 = 160.0;

/// Pane widths below which the Type, then the Date column are dropped (as in the mockup).
pub(super) const HIDE_TYPE_BELOW: f32 = 640.0;

pub(super) const HIDE_DATE_BELOW: f32 = 430.0;

/// Tile geometry for the icon views: (tile width, tile height, icon size).
pub(super) fn tile_of(view: ViewMode, t: &Theme) -> (f32, f32, f32) {
    match view {
        ViewMode::Details => (0.0, t.row, 22.0),
        ViewMode::SmallIcons => (250.0, (t.row - 6.0).max(28.0), 18.0),
        ViewMode::MediumIcons => (112.0, 118.0, 52.0),
        ViewMode::LargeIcons => (156.0, 170.0, 96.0),
        // The width is the whole column; see `list_ui`.
        ViewMode::Columns => (0.0, (t.row - 4.0).max(28.0), 18.0),
    }
}
