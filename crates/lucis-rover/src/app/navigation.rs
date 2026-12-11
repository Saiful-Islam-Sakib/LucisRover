//! Folder/file activation, tab navigation and external-open policy.

use super::App;
use crate::{services::external_launch::Request, settings::OpenFolders};
use lucis_rover_core::path::display_path;
use std::path::{Path, PathBuf};

pub(super) const MAX_OPEN_AT_ONCE: usize = 32;

impl App {
    // ---- tabs and navigation --------------------------------------------------

    pub(crate) fn navigate(&mut self, side: usize, path: PathBuf) {
        self.navigation.sides[side].address = None;
        if self.open_outside(&path) {
            return;
        }
        self.navigation.sides[side].tabs.active_mut().archive = None;
        self.pane_mut(side).navigate(path);
    }

    /// Opens `path` in a new tab next to the active one.
    pub(crate) fn open_tab(&mut self, side: usize, path: PathBuf, activate: bool) {
        if self.open_outside(&path) {
            return;
        }
        let tab = self.make_tab(path, false);
        self.navigation.sides[side]
            .tabs
            .insert_after_active(tab, activate);
    }

    pub(crate) fn close_tab(&mut self, side: usize, index: usize) {
        self.navigation.close_tab(side, index);
    }

    /// Moves a tab within or between sides (drag and drop).
    pub(crate) fn move_tab(&mut self, from: (usize, usize), to: (usize, usize)) {
        self.navigation.move_tab(from, to);
    }

    /// Enter / double-click: open the folder under the cursor, or open the selected files.
    pub(crate) fn activate(&mut self, side: usize) {
        if let Some(e) = self.pane(side).cursor_entry() {
            if e.is_dir {
                let p = e.path.clone();
                self.open_folder(side, p);
                return;
            }
            if crate::archive::is_supported(&e.path) {
                self.open_archive(e.path.clone());
                return;
            }
        }
        let files: Vec<PathBuf> = self
            .pane(side)
            .selected_entries()
            .filter(|e| !e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        if files.len() > MAX_OPEN_AT_ONCE {
            self.notify(format!(
                "Select at most {MAX_OPEN_AT_ONCE} files to open at once."
            ));
            return;
        }
        self.open_files(files);
    }

    /// Opens a folder from the file list, honoring the "Open each folder in…" setting.
    pub(crate) fn open_folder(&mut self, side: usize, path: PathBuf) {
        match self.preferences.settings.open_folders {
            OpenFolders::SameTab => self.navigate(side, path),
            OpenFolders::NewTab => self.open_tab(side, path, true),
            OpenFolders::NewWindow => {
                self.launch_external(vec![Request::Window(path)]);
            }
        }
    }

    pub(crate) fn open_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        self.launch_external(files.into_iter().map(Request::File).collect());
    }

    pub(super) fn open_with_selected(&mut self, side: usize) {
        let selected: Vec<_> = self.pane(side).selected_entries().collect();
        let path = match selected.as_slice() {
            [entry] if !entry.is_dir => entry.path.clone(),
            [] => {
                self.notify("Select one file to choose an application.");
                return;
            }
            [_] => {
                self.notify("Open with works with files, not folders.");
                return;
            }
            _ => {
                self.notify("Open with works with one file at a time.");
                return;
            }
        };
        self.launch_external(vec![Request::OpenWith(path)]);
    }

    pub(crate) fn is_bookmarked(&self, path: Option<&Path>) -> bool {
        self.features.bookmarks.contains(path)
    }

    /// Opens a bookmark: folders in the active pane, files with their default app.
    pub(crate) fn open_bookmark(&mut self, path: PathBuf) {
        match bookmark_is_file(&path) {
            Ok(true) => self.open_files(vec![path]),
            Ok(false) => self.navigate(self.navigation.active, path),
            Err(error) => self.notify(format!(
                "Couldn't open bookmark {}: {error}",
                path.display()
            )),
        }
    }

    pub(crate) fn begin_address_edit(&mut self, side: usize) {
        let text = self
            .location(side)
            .map(|p| display_path(&p))
            .unwrap_or_default();
        self.navigation.sides[side].address = Some(text);
        self.navigation.sides[side].focus_address = true;
    }
}

fn bookmark_is_file(path: &Path) -> std::io::Result<bool> {
    if !lucis_rover_core::provider::is_filesystem(path) {
        return Ok(false);
    }
    std::fs::metadata(lucis_rover_core::path::os_path(path)).map(|metadata| metadata.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_core::path::{is_page, network, os_path, server_path, this_pc};
    use std::{
        ffi::OsString,
        fs,
        os::windows::ffi::OsStringExt,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "lucis-bookmark-navigation-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
                if std::thread::panicking() {
                    eprintln!("Couldn't clean the owned bookmark fixture: {error}");
                } else {
                    panic!("Couldn't clean the owned bookmark fixture: {error}");
                }
            }
        }
    }

    #[test]
    fn bookmarks_classify_native_files_and_folders_not_their_display_aliases() {
        let fixture = Fixture::new();
        for name in [
            OsString::from("note."),
            OsString::from("space "),
            OsString::from_wide(&[0xd800, b'x' as u16]),
        ] {
            let native = fixture.0.join(&name);
            let alias = fixture
                .0
                .join(name.to_string_lossy().trim_end_matches(['.', ' ']));
            fs::write(os_path(&native), b"native bookmarked file").unwrap();
            fs::create_dir(&alias).unwrap();
            assert!(bookmark_is_file(&native).unwrap(), "{native:?}");
            assert!(!bookmark_is_file(&alias).unwrap());
            assert_eq!(
                fs::read(os_path(&native)).unwrap(),
                b"native bookmarked file"
            );
        }
        let directory = fixture.0.join("folder.");
        let alias = fixture.0.join("folder");
        fs::create_dir(os_path(&directory)).unwrap();
        fs::write(&alias, b"different alias file").unwrap();
        assert!(!bookmark_is_file(&directory).unwrap());
        assert!(bookmark_is_file(&alias).unwrap());
        assert_eq!(fs::read(alias).unwrap(), b"different alias file");
    }

    #[test]
    fn unavailable_bookmarks_report_inspection_errors_instead_of_navigating() {
        let fixture = Fixture::new();
        assert!(bookmark_is_file(&fixture.0.join("missing")).is_err());
        assert!(bookmark_is_file(&fixture.0.join("bad\0name")).is_err());
    }

    #[test]
    fn virtual_bookmarks_do_not_require_filesystem_metadata() {
        for path in [
            this_pc(),
            network(),
            server_path("lucis-owned-unqueried-host"),
        ] {
            assert!(is_page(&path));
            assert!(!bookmark_is_file(&path).unwrap());
        }
        assert!(!bookmark_is_file(Path::new("FtP://lucis-owned-unqueried-host/path")).unwrap());
    }
}
