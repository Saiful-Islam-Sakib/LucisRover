//! Feature state and non-rendering logic.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(super) const FILE: &str = "search-folders.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SearchFolder {
    pub name: String,
    #[serde(with = "lucis_rover_core::path_serde")]
    pub folder: PathBuf,
    pub query: String,
}

pub(crate) struct Dialog {
    /// Index of the search being edited; `None` saves a new one.
    pub(super) editing: Option<usize>,
    pub(super) name: String,
    pub(super) folder: PathBuf,
    pub(super) query: String,
    pub(super) focus: bool,
    pub(super) error: Option<String>,
}

#[derive(Default)]
pub(crate) struct SearchFolders {
    pub list: Vec<SearchFolder>,
    pub dialog: Option<Dialog>,
}

impl SearchFolders {
    pub(crate) fn load() -> Self {
        let list = crate::session::Session::read_config(FILE)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self { list, dialog: None }
    }

    pub(super) fn save(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(&self.list).map_err(|e| e.to_string())?;
        crate::session::Session::write_config(FILE, &json)
            .map_err(|e| format!("Couldn't save the search: {e}"))
    }

    /// The saved name of `query` in `folder`, if it's one of ours.
    pub(crate) fn name_of(&self, folder: &Path, query: &str) -> Option<String> {
        self.list
            .iter()
            .find(|f| f.folder == folder && f.query == query)
            .map(|f| f.name.clone())
    }
}

pub(crate) enum SfAction {
    Open(usize),
    NewTab(usize),
    Edit(usize),
    Remove(usize),
}

/// A short default name for a query: the query itself, trimmed.
pub(super) fn default_name(query: &str) -> String {
    let q = query.trim();
    let mut name: String = q.chars().take(40).collect();
    if q.chars().count() > 40 {
        name.push('…');
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_lookup() {
        assert_eq!(default_name("  ext:pdf  "), "ext:pdf");
        assert_eq!(default_name(&"x".repeat(50)).chars().count(), 41);
        let sf = SearchFolders {
            list: vec![SearchFolder {
                name: "PDFs".into(),
                folder: PathBuf::from(r"C:\Docs"),
                query: "ext:pdf".into(),
            }],
            dialog: None,
        };
        assert_eq!(
            sf.name_of(Path::new(r"C:\Docs"), "ext:pdf").as_deref(),
            Some("PDFs")
        );
        assert_eq!(sf.name_of(Path::new(r"C:\Other"), "ext:pdf"), None);
    }
}
