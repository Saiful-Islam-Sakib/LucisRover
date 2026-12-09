//! Live preferences and applied-theme state, separate from persistence bookkeeping.

use crate::settings::Settings;
use std::time::Instant;

pub(crate) struct Preferences {
    pub(crate) settings: Settings,
    pub(in crate::app) applied: Option<Settings>,
    pub(in crate::app) theme_poll: Instant,
    /// Last applied backdrop: (material, dark frame, material active).
    pub(in crate::app) backdrop: Option<(crate::settings::Backdrop, bool, bool)>,
}
