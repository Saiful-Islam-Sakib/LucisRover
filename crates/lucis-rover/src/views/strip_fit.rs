//! How much of a pane's command strip fits its width.
//!
//! The strip has a left part (new folder, edit commands, terminal, plugin buttons) and a right
//! part (sort, view, details, more). Both are laid out from their own edge, so when a pane is too
//! narrow they would draw over each other. Instead the strip measures each step below and uses
//! the first one that fits; anything folded away stays reachable from the More menu (or, for the
//! details pane, from the View menu).

/// Steps from the full strip to the most compact. Each step also keeps every earlier reduction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fit {
    /// Every label shown.
    Full,
    /// "Terminal" and "Details" lose their labels.
    ShortLabels,
    /// Icons only.
    NoLabels,
    /// The Details button is hidden; the View menu still toggles the details pane.
    NoDetails,
    /// Terminal and plugin buttons move into the More menu.
    FoldTools,
    /// Cut, Copy, Paste, Rename and Delete also move into the More menu.
    FoldEdit,
    /// New folder moves into the More menu too, so the left part is empty. A dual pane at the
    /// window's minimum width needs this.
    FoldNew,
}

impl Fit {
    const STEPS: [Fit; 7] = [
        Fit::Full,
        Fit::ShortLabels,
        Fit::NoLabels,
        Fit::NoDetails,
        Fit::FoldTools,
        Fit::FoldEdit,
        Fit::FoldNew,
    ];

    /// "New folder", "View" and "Sort".
    pub(crate) fn primary_labels(self) -> bool {
        self <= Fit::ShortLabels
    }

    /// "Terminal" and "Details".
    pub(crate) fn secondary_labels(self) -> bool {
        self == Fit::Full
    }

    pub(crate) fn details_button(self) -> bool {
        self < Fit::NoDetails
    }

    /// Terminal and plugin buttons on the strip rather than in the More menu.
    pub(crate) fn tools_inline(self) -> bool {
        self < Fit::FoldTools
    }

    /// Edit commands on the strip rather than in the More menu.
    pub(crate) fn edit_inline(self) -> bool {
        self < Fit::FoldEdit
    }

    /// New folder on the strip rather than in the More menu.
    pub(crate) fn new_inline(self) -> bool {
        self < Fit::FoldNew
    }

    /// The first step whose strip needs no more than `available` points, or the most compact
    /// step when none does.
    pub(crate) fn choose(available: f32, needed: impl Fn(Fit) -> f32) -> Fit {
        Self::STEPS
            .into_iter()
            .find(|&fit| needed(fit) <= available)
            .unwrap_or(Fit::FoldNew)
    }
}

#[cfg(test)]
mod tests {
    use super::Fit;

    #[test]
    fn steps_only_ever_remove_items() {
        let mut previous = Fit::Full;
        for fit in Fit::STEPS {
            assert!(previous <= fit);
            assert!(fit.primary_labels() <= previous.primary_labels());
            assert!(fit.secondary_labels() <= previous.secondary_labels());
            assert!(fit.details_button() <= previous.details_button());
            assert!(fit.tools_inline() <= previous.tools_inline());
            assert!(fit.edit_inline() <= previous.edit_inline());
            assert!(fit.new_inline() <= previous.new_inline());
            previous = fit;
        }
        assert!(Fit::Full.primary_labels() && Fit::Full.secondary_labels());
        assert!(!Fit::FoldEdit.edit_inline() && !Fit::FoldEdit.tools_inline());
        assert!(Fit::FoldEdit.new_inline());
    }

    #[test]
    fn the_first_step_that_fits_wins_and_the_most_compact_is_the_fallback() {
        let widths = |fit: Fit| match fit {
            Fit::Full => 900.0,
            Fit::ShortLabels => 800.0,
            Fit::NoLabels => 600.0,
            Fit::NoDetails => 560.0,
            Fit::FoldTools => 500.0,
            Fit::FoldEdit => 300.0,
            Fit::FoldNew => 200.0,
        };
        assert_eq!(Fit::choose(2000.0, widths), Fit::Full);
        assert_eq!(Fit::choose(900.0, widths), Fit::Full);
        assert_eq!(Fit::choose(899.0, widths), Fit::ShortLabels);
        assert_eq!(Fit::choose(580.0, widths), Fit::NoDetails);
        assert_eq!(Fit::choose(510.0, widths), Fit::FoldTools);
        assert_eq!(Fit::choose(320.0, widths), Fit::FoldEdit);
        assert_eq!(Fit::choose(250.0, widths), Fit::FoldNew);
        assert_eq!(Fit::choose(10.0, widths), Fit::FoldNew);
    }

    #[test]
    fn the_most_compact_step_leaves_nothing_on_the_left() {
        // A dual pane at the window's 640-point minimum has no room for any left-side button
        // next to Sort, View and More; anything left there overlapped them.
        let compact = *Fit::STEPS.last().unwrap();
        assert!(!compact.new_inline() && !compact.edit_inline() && !compact.tools_inline());
    }
}
