use super::operation_changes::Changes;
use std::{collections::HashMap, path::PathBuf};

pub(crate) struct PaneListing {
    pub(crate) tab: u64,
    pub(crate) generation: u64,
    pub(crate) path: PathBuf,
}

#[derive(Default)]
pub(crate) struct ListingRevisions {
    observed: HashMap<u64, (u64, PathBuf)>,
}

impl ListingRevisions {
    pub(crate) fn update<'a>(
        &mut self,
        panes: impl IntoIterator<Item = &'a PaneListing>,
    ) -> Changes {
        let mut changed = Changes::default();
        let mut observed = HashMap::new();
        for pane in panes {
            let current = (pane.generation, pane.path.clone());
            if self.observed.get(&pane.tab) != Some(&current) {
                changed.include(&pane.path);
            }
            observed.insert(pane.tab, current);
        }
        self.observed = observed;
        changed
    }
}
