use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkKind {
    /// Points to a path; Windows requires Developer Mode or symbolic-link privileges.
    Symbolic,
    /// A second name for the same file on the same volume.
    Hard,
    /// A directory that redirects to another directory on a local Windows volume.
    Junction,
}

impl LinkKind {
    pub fn noun(self) -> &'static str {
        match self {
            Self::Symbolic => "symbolic link",
            Self::Hard => "hard link",
            Self::Junction => "junction",
        }
    }
}
