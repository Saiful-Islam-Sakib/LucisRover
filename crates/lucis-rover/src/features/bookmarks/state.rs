//! Bookmark edits independent of popup geometry and keyboard focus.

use std::path::PathBuf;

use crate::bookmarks::{Bookmark, Bookmarks};

pub(super) struct BookmarkDraft {
    pub(super) path: PathBuf,
    pub(super) draft: Bookmark,
    pub(super) created: bool,
}

impl BookmarkDraft {
    pub(super) fn new(path: PathBuf, bookmarks: &mut Bookmarks) -> Self {
        let created = bookmarks.find(&path).is_none();
        let index = bookmarks.add(path.clone());
        Self {
            path,
            draft: bookmarks.items[index].clone(),
            created,
        }
    }

    pub(super) fn commit(self, bookmarks: &mut Bookmarks) {
        if let Some(index) = bookmarks.find(&self.path) {
            bookmarks.update(index, self.draft);
        }
    }

    pub(super) fn remove(&self, bookmarks: &mut Bookmarks) {
        if let Some(index) = bookmarks.find(&self.path) {
            bookmarks.remove(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::Tag;

    #[test]
    fn commit_resolves_identity_and_keeps_store_normalization() {
        let mut bookmarks = Bookmarks::default();
        let first = PathBuf::from(r"C:\bookmark-fixture\first");
        let second = PathBuf::from(r"C:\bookmark-fixture\second");
        let index = bookmarks.add(first.clone());
        bookmarks.items[index].shortcut = Some(3);
        bookmarks.add(second.clone());

        let mut edit = BookmarkDraft::new(second.clone(), &mut bookmarks);
        edit.draft.name = "Client".into();
        edit.draft.folder = r" Work // Clients\ ".into();
        edit.draft.color = Some(Tag::Blue);
        edit.draft.shortcut = Some(3);
        assert_ne!(bookmarks.items[1].name, "Client");
        bookmarks.items.swap(0, 1);
        edit.commit(&mut bookmarks);

        let saved = &bookmarks.items[bookmarks.find(&second).unwrap()];
        assert_eq!(saved.name, "Client");
        assert_eq!(saved.folder, "Work/Clients");
        assert_eq!(saved.color, Some(Tag::Blue));
        assert_eq!(saved.shortcut, Some(3));
        assert_eq!(
            bookmarks.items[bookmarks.find(&first).unwrap()].shortcut,
            None
        );
    }

    #[test]
    fn stale_draft_does_not_recreate_a_removed_bookmark() {
        let mut bookmarks = Bookmarks::default();
        let edit = BookmarkDraft::new(
            PathBuf::from(r"C:\bookmark-fixture\removed"),
            &mut bookmarks,
        );
        edit.remove(&mut bookmarks);
        edit.commit(&mut bookmarks);
        assert!(bookmarks.items.is_empty());
    }
}
