use super::operation_changes::Changes;
use std::{collections::HashMap, path::PathBuf};

pub struct PaneListing {
    pub tab: u64,
    pub generation: u64,
    pub path: PathBuf,
}

#[derive(Default)]
pub struct ListingRevisions {
    observed: HashMap<u64, (u64, PathBuf)>,
}

impl ListingRevisions {
    pub fn update<'a>(&mut self, panes: impl IntoIterator<Item = &'a PaneListing>) -> Changes {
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
