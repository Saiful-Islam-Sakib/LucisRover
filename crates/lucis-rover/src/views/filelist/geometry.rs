//! Browsing metrics and per-mode tile geometry.

use crate::{settings::ViewMode, theme::Theme};

pub(super) const HEADER_H: f32 = 32.0;

pub(super) const PAD_X: f32 = 16.0;

pub(super) const ROW_PAD: f32 = 12.0;

pub(super) const MIN_NAME: f32 = 160.0;

/// Pane widths below which the Type, then the Date column are dropped (as in the mockup).
pub(super) const HIDE_TYPE_BELOW: f32 = 640.0;

pub(super) const HIDE_DATE_BELOW: f32 = 430.0;

pub(super) fn fit_columns(mut widths: [f32; 3], width: f32) -> [f32; 3] {
    let visible = (if width >= HIDE_DATE_BELOW {
        widths[0]
    } else {
        0.0
    }) + (if width >= HIDE_TYPE_BELOW {
        widths[1]
    } else {
        0.0
    }) + widths[2];
    let budget = (width - 2.0 * ROW_PAD - MIN_NAME).max(0.0);
    if visible > budget {
        widths = widths.map(|value| value * budget / visible);
    }
    widths
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_columns_fit_resized_panes_without_displacing_the_name() {
        for width in [180.0_f32, 300.0, 429.0, 430.0, 639.0, 640.0, 900.0] {
            let fitted = fit_columns([800.0; 3], width);
            let metadata = (if width >= HIDE_DATE_BELOW {
                fitted[0]
            } else {
                0.0
            }) + (if width >= HIDE_TYPE_BELOW {
                fitted[1]
            } else {
                0.0
            }) + fitted[2];
            assert!(metadata <= (width - 2.0 * ROW_PAD - MIN_NAME).max(0.0) + 0.001);
            assert_eq!(
                fit_columns([160.0, 130.0, 90.0], 900.0),
                [160.0, 130.0, 90.0]
            );
        }
    }
}
