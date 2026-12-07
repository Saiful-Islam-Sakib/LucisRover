//! Feature state and non-rendering logic.

use lucis_rover_ops::batch::{self, Item, Preview, Rules};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExtMode {
    Keep,
    Lower,
    Change,
}

pub(crate) struct BatchRename {
    pub(super) side: usize,
    pub(super) items: Vec<Item>,
    pub(super) rules: Rules,
    pub(super) ext_mode: ExtMode,
    pub(super) ext_text: String,
    /// Lower-case paths of everything in the items' folders, to flag clashes without disk reads
    /// every frame.
    pub(super) taken: HashSet<String>,
    pub(super) cache: Option<(Rules, Result<Vec<Preview>, String>)>,
    pub(super) focus: u8,
}

impl BatchRename {
    pub(super) fn effective_rules(&self) -> Rules {
        let mut r = self.rules.clone();
        r.ext_lower = self.ext_mode == ExtMode::Lower;
        r.new_ext = (self.ext_mode == ExtMode::Change).then(|| self.ext_text.trim().to_owned());
        r
    }

    pub(super) fn preview(&mut self) -> &Result<Vec<Preview>, String> {
        let rules = self.effective_rules();
        if self.cache.as_ref().is_none_or(|(r, _)| *r != rules) {
            let taken = &self.taken;
            let exists = |p: &Path| taken.contains(&p.to_string_lossy().to_lowercase());
            let result = batch::preview(&self.items, &rules, &exists);
            self.cache = Some((rules, result));
        }
        &self.cache.as_ref().expect("just filled").1
    }
}

pub(super) fn listing(dirs: &HashSet<PathBuf>) -> HashSet<String> {
    dirs.iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path().to_string_lossy().to_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_tracks_extension_and_rule_edits_including_regex_recovery() {
        let mut rename = BatchRename {
            side: 0,
            items: vec![Item {
                path: PathBuf::from(r"C:\fixture\Report.TXT"),
                is_dir: false,
                date: String::new(),
            }],
            rules: Rules::default(),
            ext_mode: ExtMode::Keep,
            ext_text: String::new(),
            taken: HashSet::new(),
            cache: None,
            focus: 0,
        };
        assert_eq!(rename.preview().as_ref().unwrap()[0].new, "Report.TXT");
        rename.ext_mode = ExtMode::Lower;
        assert_eq!(rename.preview().as_ref().unwrap()[0].new, "Report.txt");
        rename.ext_mode = ExtMode::Change;
        rename.ext_text = " md ".into();
        assert_eq!(rename.preview().as_ref().unwrap()[0].new, "Report.md");
        rename.rules.regex = true;
        rename.rules.find = "[".into();
        assert!(rename.preview().is_err());
        rename.rules.find = "^Report$".into();
        rename.rules.replace = "Summary".into();
        assert_eq!(rename.preview().as_ref().unwrap()[0].new, "Summary.md");
        rename.ext_mode = ExtMode::Keep;
        assert_eq!(rename.preview().as_ref().unwrap()[0].new, "Summary.TXT");
    }
}
