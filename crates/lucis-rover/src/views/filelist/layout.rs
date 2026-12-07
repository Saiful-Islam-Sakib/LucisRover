//! Renderer-independent virtual rows, viewport ranges and scroll geometry.

use lucis_rover_core::pane::GroupRun;

#[derive(Clone, Copy)]
pub(super) enum Row {
    Header(usize),
    /// `count` items starting at view position `start`.
    Items(usize, usize),
}

/// Rows of the virtual list with their y offsets. Flat (ungrouped) layouts are computed on the
/// fly so a 100k-item folder doesn't allocate per frame.
pub(super) enum Layout {
    Flat {
        len: usize,
        cols: usize,
        h: f32,
    },
    Grouped {
        rows: Vec<(f32, Row)>,
        total: f32,
        h: f32,
    },
}

impl Layout {
    pub(super) fn new(len: usize, groups: &[GroupRun], cols: usize, h: f32, header_h: f32) -> Self {
        if groups.is_empty() {
            return Layout::Flat { len, cols, h };
        }
        let mut rows = Vec::new();
        let mut y = 0.0;
        for (g, run) in groups.iter().enumerate() {
            rows.push((y, Row::Header(g)));
            y += header_h;
            let mut i = 0;
            while i < run.len {
                let n = cols.min(run.len - i);
                rows.push((y, Row::Items(run.start + i, n)));
                y += h;
                i += n;
            }
        }
        Layout::Grouped { rows, total: y, h }
    }

    pub(super) fn total(&self) -> f32 {
        match self {
            Layout::Flat { len, cols, h } => len.div_ceil(*cols) as f32 * h,
            Layout::Grouped { total, .. } => *total,
        }
    }

    /// Rows intersecting `top..bottom`, with their y offset and height.
    pub(super) fn visible(&self, top: f32, bottom: f32, header_h: f32) -> Vec<(f32, f32, Row)> {
        match self {
            Layout::Flat { len, cols, h } => {
                let n = len.div_ceil(*cols);
                let first = ((top / h).floor().max(0.0) as usize).min(n);
                let last = ((bottom / h).ceil().max(0.0) as usize).min(n);
                (first..last)
                    .map(|r| {
                        let start = r * cols;
                        (
                            r as f32 * h,
                            *h,
                            Row::Items(start, (*cols).min(len - start)),
                        )
                    })
                    .collect()
            }
            Layout::Grouped { rows, .. } => {
                let first = rows.partition_point(|(y, _)| *y < top).saturating_sub(1);
                rows[first..]
                    .iter()
                    .take_while(|(y, _)| *y < bottom)
                    .map(|&(y, row)| {
                        let rh = match row {
                            Row::Header(_) => header_h,
                            Row::Items(..) => self.item_h(),
                        };
                        (y, rh, row)
                    })
                    .collect()
            }
        }
    }

    pub(super) fn item_h(&self) -> f32 {
        match self {
            Layout::Flat { h, .. } | Layout::Grouped { h, .. } => *h,
        }
    }

    /// The y range of the row holding view position `pos`.
    pub(super) fn span_of(&self, pos: usize) -> Option<(f32, f32)> {
        match self {
            Layout::Flat { cols, h, len } => {
                (pos < *len).then(|| ((pos / cols) as f32 * h, (pos / cols + 1) as f32 * h))
            }
            Layout::Grouped { rows, total, .. } => {
                rows.iter().enumerate().find_map(|(i, (y, r))| {
                    matches!(r, Row::Items(s, n) if (*s..*s + *n).contains(&pos))
                        .then(|| (*y, rows.get(i + 1).map(|(ny, _)| *ny).unwrap_or(*total)))
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_grouped_item_keeps_its_render_height() {
        let groups = [GroupRun {
            start: 0,
            len: 1,
            label: "Files".into(),
        }];
        let layout = Layout::new(1, &groups, 1, 36.0, 32.0);
        let rows = layout.visible(0.0, 200.0, 32.0);
        let (y, height, row) = rows[1];
        assert!(matches!(row, Row::Items(0, 1)));
        assert_eq!(height, 36.0);
        assert_eq!(layout.span_of(0), Some((y, y + height)));
        assert_eq!(layout.total(), y + height);
    }

    #[test]
    fn trailing_partial_grid_rows_match_the_scroll_span() {
        let groups = [GroupRun {
            start: 0,
            len: 5,
            label: "Files".into(),
        }];
        let layout = Layout::new(5, &groups, 3, 100.0, 32.0);
        let rows = layout.visible(120.0, 240.0, 32.0);
        let &(y, height, row) = rows
            .iter()
            .find(|(_, _, row)| matches!(row, Row::Items(3, 2)))
            .expect("last row is visible");
        assert!(matches!(row, Row::Items(3, 2)));
        assert_eq!(layout.span_of(3), Some((y, y + height)));
        assert_eq!(layout.span_of(4), Some((y, y + height)));
        assert_eq!(layout.span_of(5), None);
        assert_eq!(layout.total(), y + height);
    }
}
