//! Feature state and non-rendering logic.

use std::path::PathBuf;

use crate::tags::Tags;

/// What the Tags submenu asked for.
pub(crate) enum TagMenu {
    /// Turn `tag` on or off for the selection (or `path` when it isn't selected).
    Toggle {
        tag: String,
        on: bool,
        path: PathBuf,
    },
    New(PathBuf),
}

/// What the sidebar's TAGS section asked for.
pub(crate) enum TagSide {
    Show(String),
    Edit(String),
    Delete(String),
    New,
}

pub(crate) struct TagEditor {
    /// The tag being edited; `None` creates a new one.
    pub(super) original: Option<String>,
    pub(super) name: String,
    pub(super) color: Option<[u8; 3]>,
    /// A new tag is applied to these right away.
    pub(super) apply_to: Vec<PathBuf>,
    pub(super) error: Option<String>,
    pub(super) focus: u8,
}

impl TagEditor {
    pub(super) fn save(&self, tags: &mut Tags) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Type a name for the tag.".into());
        }
        let saved = match &self.original {
            Some(old) => tags.edit(old, name, self.color),
            None => tags.create(name, self.color),
        };
        if !saved {
            return Err(format!("There's already a tag called \"{name}\"."));
        }
        if self.original.is_none() && !self.apply_to.is_empty() {
            tags.set(&self.apply_to, name, true);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_errors_preserve_tags_and_creation_applies_only_after_validation() {
        let mut tags = Tags::default();
        let before = tags.clone();
        let path = PathBuf::from(r"C:\fixture\file.txt");
        let mut editor = TagEditor {
            original: None,
            name: " ".into(),
            color: None,
            apply_to: vec![path.clone()],
            error: None,
            focus: 0,
        };
        assert!(editor.save(&mut tags).is_err());
        editor.name = " red ".into();
        assert!(editor.save(&mut tags).is_err());
        assert_eq!(tags, before);
        editor.name = " Project ".into();
        editor.save(&mut tags).unwrap();
        assert!(tags.has(&path, "Project"));
        editor.original = Some("Project".into());
        editor.name = "Work".into();
        editor.save(&mut tags).unwrap();
        assert!(tags.has(&path, "Work"));
        assert!(!tags.has(&path, "Project"));
    }
}
