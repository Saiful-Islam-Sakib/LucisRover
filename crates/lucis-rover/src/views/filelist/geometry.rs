//! Browsing metrics and per-mode tile geometry.

use crate::{
    settings::{ColumnWidth, DetailColumn, ViewMode},
    theme::Theme,
};

pub(super) const HEADER_H: f32 = 32.0;

pub(super) const PAD_X: f32 = 16.0;

pub(super) const ROW_PAD: f32 = 12.0;

pub(super) const MIN_NAME: f32 = 160.0;

/// Pane width below which plugin columns are left out.
pub(super) const HIDE_TYPE_BELOW: f32 = 640.0;

/// A Details column as drawn: `column` is the stored choice, `shows` what it displays (search
/// results show the folder in the Type column unless Folder is chosen too).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shown {
    pub column: DetailColumn,
    pub shows: DetailColumn,
    pub width: f32,
}

/// The chosen columns that fit beside a readable name. Columns left of the last are dropped
/// from the right first (the last is usually Size); what remains shrinks to fit.
pub(super) fn fit_columns(columns: &[ColumnWidth], results: bool, width: f32) -> Vec<Shown> {
    let has_folder = columns.iter().any(|c| c.column == DetailColumn::Folder);
    let mut shown: Vec<Shown> = columns
        .iter()
        .filter(|c| results || c.column != DetailColumn::Folder)
        .map(|c| Shown {
            column: c.column,
            shows: if c.column == DetailColumn::Type && results && !has_folder {
                DetailColumn::Folder
            } else {
                c.column
            },
            width: c.width,
        })
        .collect();
    let budget = (width - 2.0 * ROW_PAD - MIN_NAME).max(0.0);
    let sum = |v: &[Shown]| v.iter().map(|c| c.width).sum::<f32>();
    while shown.len() > 1 && sum(&shown) > budget {
        let mut drop = shown.len() - 2;
        // In results the folder says where a hit is: it goes after the column before it.
        if shown[drop].shows == DetailColumn::Folder && drop > 0 {
            drop -= 1;
        }
        shown.remove(drop);
    }
    let total = sum(&shown);
    if total > budget {
        for c in &mut shown {
            c.width *= budget / total;
        }
    }
    shown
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

    fn defaults() -> Vec<ColumnWidth> {
        [
            (DetailColumn::Modified, 160.0),
            (DetailColumn::Type, 130.0),
            (DetailColumn::Size, 90.0),
        ]
        .map(|(column, width)| ColumnWidth { column, width })
        .to_vec()
    }

    #[test]
    fn narrow_panes_drop_columns_from_the_right_but_keep_size_and_the_name() {
        let kinds = |width| -> Vec<_> {
            fit_columns(&defaults(), false, width)
                .iter()
                .map(|c| c.column)
                .collect()
        };
        assert_eq!(
            kinds(900.0),
            [
                DetailColumn::Modified,
                DetailColumn::Type,
                DetailColumn::Size
            ]
        );
        assert_eq!(kinds(500.0), [DetailColumn::Modified, DetailColumn::Size]);
        assert_eq!(kinds(420.0), [DetailColumn::Size]);
        for width in [100.0_f32, 180.0, 300.0, 429.0, 639.0, 900.0] {
            let total: f32 = fit_columns(
                &[ColumnWidth {
                    column: DetailColumn::Size,
                    width: 800.0,
                }],
                false,
                width,
            )
            .iter()
            .map(|c| c.width)
            .sum();
            assert!(total <= (width - 2.0 * ROW_PAD - MIN_NAME).max(0.0) + 0.001);
        }
    }

    #[test]
    fn narrow_results_keep_the_folder_before_the_date() {
        let kinds = |results| -> Vec<_> {
            fit_columns(&defaults(), results, 560.0)
                .iter()
                .map(|c| c.shows)
                .collect()
        };
        assert_eq!(kinds(true), [DetailColumn::Folder, DetailColumn::Size]);
        assert_eq!(kinds(false), [DetailColumn::Modified, DetailColumn::Size]);
    }

    #[test]
    fn search_results_show_the_folder_in_type_unless_folder_is_chosen() {
        let shown = fit_columns(&defaults(), true, 900.0);
        assert_eq!(shown[1].column, DetailColumn::Type);
        assert_eq!(shown[1].shows, DetailColumn::Folder);
        let mut with_folder = defaults();
        with_folder.insert(
            2,
            ColumnWidth {
                column: DetailColumn::Folder,
                width: 200.0,
            },
        );
        let shown = fit_columns(&with_folder, true, 2000.0);
        assert_eq!(shown[1].shows, DetailColumn::Type);
        assert_eq!(shown[2].shows, DetailColumn::Folder);
        assert!(
            fit_columns(&with_folder, false, 2000.0)
                .iter()
                .all(|c| c.column != DetailColumn::Folder)
        );
    }
}
