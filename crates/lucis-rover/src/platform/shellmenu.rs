#![forbid(unsafe_code)]

use lucis_rover_platform::shell_menu::Action;
pub(crate) use lucis_rover_platform::shell_menu::{
    Event, Reply, Request, Signal, Target, Waiting, Work, nudge_pointer, run, set_dark,
};

impl From<Action> for crate::commands::Cmd {
    fn from(action: Action) -> Self {
        match action {
            Action::CutItems => Self::CutItems,
            Action::CopyItems => Self::CopyItems,
            Action::Paste => Self::Paste,
            Action::Trash => Self::Trash,
            Action::Rename => Self::Rename,
            Action::NewFolder => Self::NewFolder,
            Action::Refresh => Self::Refresh,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    /// Touches the real clipboard, so it only runs on request.
    #[test]
    #[ignore = "changes the clipboard; requires LUCIS_ROVER_ALLOW_CLIPBOARD_TESTS=1"]
    fn one_menu_covers_items_from_several_folders() {
        crate::platform::require_live_test("LUCIS_ROVER_ALLOW_CLIPBOARD_TESTS");
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                if let Err(error) = fs::remove_dir_all(&self.0) {
                    if std::thread::panicking() {
                        eprintln!("Couldn't clean the owned clipboard fixture: {error}");
                    } else {
                        panic!("Couldn't clean the owned clipboard fixture: {error}");
                    }
                }
            }
        }
        let root = std::env::temp_dir().join(format!(
            "lucis-shell-clipboard-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir(&root).unwrap();
        let root = Fixture(root);
        let files = [
            root.0.join("one").join("a.txt"),
            root.0.join("two").join("b.txt"),
        ];
        for file in &files {
            fs::create_dir(file.parent().unwrap()).unwrap();
            fs::write(file, "x").unwrap();
        }
        lucis_rover_platform::shell_menu::test_support::copy_files(files.to_vec()).unwrap();
        let copied = crate::winops::clipboard_files().unwrap().unwrap();
        assert!(!copied.cut);
        let tail = |path: &PathBuf| {
            path.iter()
                .rev()
                .take(2)
                .map(|part| part.to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            copied.paths.iter().map(tail).collect::<Vec<_>>(),
            files.iter().map(tail).collect::<Vec<_>>()
        );
    }
}
