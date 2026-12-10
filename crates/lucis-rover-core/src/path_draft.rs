//! Editable path text that retains an exact native selection until the text is edited.
//! Equality and persistence use the selected target, not its display text.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default)]
pub struct PathDraft {
    native: PathBuf,
    text: String,
}

impl PartialEq for PathDraft {
    fn eq(&self, other: &Self) -> bool {
        self.value() == other.value()
    }
}

impl Eq for PathDraft {}

impl Serialize for PathDraft {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        crate::path_serde::serialize(self.value().as_ref(), serializer)
    }
}

impl<'de> Deserialize<'de> for PathDraft {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        crate::path_serde::deserialize(deserializer).map(Self::from)
    }
}

impl From<PathBuf> for PathDraft {
    fn from(native: PathBuf) -> Self {
        let text = native.as_os_str().to_string_lossy().into_owned();
        Self { native, text }
    }
}

impl PathDraft {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn text_mut(&mut self) -> &mut String {
        &mut self.text
    }

    /// Records an explicit edit even when its text matches a native name's display alias.
    pub fn apply_edit(&mut self) {
        self.native = self.typed_path();
    }

    pub fn value(&self) -> Cow<'_, Path> {
        if self.text == self.native.as_os_str().to_string_lossy() {
            Cow::Borrowed(&self.native)
        } else {
            Cow::Owned(self.typed_path())
        }
    }

    fn typed_path(&self) -> PathBuf {
        PathBuf::from(self.text.trim().trim_matches('"'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn native_selection_and_explicit_replacement_text_are_distinct_targets() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let native = Path::new(r"C:\owner").join(OsString::from_wide(&[0xd800]));
        let mut draft = PathDraft::from(native.clone());
        assert_eq!(draft.value().as_ref(), native);
        let displayed = PathBuf::from(draft.text());
        assert_ne!(displayed, native);
        draft.apply_edit();
        assert_eq!(draft.value().as_ref(), displayed);
        assert_ne!(draft.value().as_ref(), native);
    }

    #[test]
    fn selected_literal_spaces_survive_and_edited_quoted_paths_keep_their_contents() {
        let native = PathBuf::from(r"C:\owner\literal ");
        let mut draft = PathDraft::from(native.clone());
        assert_eq!(draft.value().as_ref(), native);
        *draft.text_mut() = r#"  "C:\other\literal "  "#.into();
        assert_eq!(draft.value().as_ref(), Path::new(r"C:\other\literal "));
        draft.apply_edit();
        assert_eq!(draft.value().as_ref(), Path::new(r"C:\other\literal "));
    }
}
