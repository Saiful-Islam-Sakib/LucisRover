use crate::services::tasks::CancelToken;

use super::{Comp, Info, detect_all, long_paths_enabled, updates};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    LongPaths,
    Detect,
    Updates,
}

impl Kind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::LongPaths => "Checking Windows settings…",
            Self::Detect => "Looking for components…",
            Self::Updates => "Checking for component updates…",
        }
    }

    pub(super) fn perform(self, cancel: &CancelToken) -> Report {
        let long_paths = (!cancel.is_cancelled()).then(long_paths_enabled);
        let info = (self != Self::LongPaths).then(|| detect_all(Some(cancel.flag())));
        let windows_search = (self != Self::LongPaths).then(crate::winsearch::service_running);
        let check = if self == Self::Updates && !cancel.is_cancelled() {
            info.as_ref()
                .map(|info| updates::check(info, Some(cancel.flag())))
        } else {
            None
        };
        Report {
            info,
            windows_search,
            check,
            long_paths,
            cancelled: cancel.is_cancelled(),
        }
    }
}

#[derive(Default)]
pub(super) struct Report {
    pub(super) info: Option<HashMap<Comp, Info>>,
    pub(super) windows_search: Option<Result<bool, String>>,
    pub(super) check: Option<updates::UpdateCheck>,
    pub(super) long_paths: Option<Result<bool, String>>,
    pub(super) cancelled: bool,
}

impl Report {
    pub(super) fn diagnostics(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if let Some(Err(error)) = &self.long_paths {
            errors.push(error.clone());
        }
        if let Some(info) = &self.info {
            errors.extend(Comp::ALL.into_iter().filter_map(|comp| {
                info.get(&comp)
                    .and_then(|info| info.error.as_ref())
                    .map(|error| format!("{}: {error}", comp.label()))
            }));
        }
        if let Some(Err(error)) = &self.windows_search {
            errors.push(format!("Windows Search: {error}"));
        }
        if !self.cancelled
            && let Some(check) = &self.check
        {
            errors.extend(check.errors.iter().cloned());
        }
        errors
    }
}
