use super::App;
use crate::shellmenu::{Reply, Request, Target};
use std::path::{Path, PathBuf};

impl App {
    pub(crate) fn send_shell(&mut self, request: Request) {
        if let Err(error) = self.services.shell.send(request) {
            self.notify(error);
        }
    }

    pub(super) fn poll_shell(&mut self) -> Vec<String> {
        let mut update = self.services.shell.poll();
        if update.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because a Windows shell request failed. Check its outcome before retrying."
                    .into(),
            );
        }
        for reply in update.replies {
            if self.features.ops.quitting || self.features.ops.confirm_quit {
                self.cancel_quit();
                update.notices.push(
                    "Closing paused to handle the command chosen in the Windows shell menu.".into(),
                );
            }
            let previous_notice = self.presentation.notice.clone();
            match reply {
                Reply::Run {
                    command,
                    target,
                    origin,
                } => {
                    let side = self.navigation.active;
                    if menu_target_is_current(
                        origin.as_deref(),
                        &target,
                        self.location(side).as_deref(),
                        &self.selected_paths(side),
                    ) {
                        self.run(command.into());
                    } else {
                        self.notify(
                            "That menu no longer matches the active folder and selection. Open it again from the file list to run this command.",
                        );
                    }
                }
                Reply::OpenFolder(path) => self.open_folder(self.navigation.active, path),
            }
            if self.presentation.notice != previous_notice
                && let Some((notice, _)) = &self.presentation.notice
            {
                update.notices.push(notice.clone());
            }
        }
        update.notices
    }
}

fn menu_target_is_current(
    origin: Option<&Path>,
    target: &Target,
    current: Option<&Path>,
    selected: &[PathBuf],
) -> bool {
    origin == current
        && match target {
            Target::Items(paths) => !paths.is_empty() && paths == selected,
            Target::Background(path) => Some(path.as_path()) == current,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    #[test]
    fn delayed_menu_commands_cannot_use_changed_selection_or_destination() {
        let folder = Path::new(r"C:\owned");
        let selected = vec![folder.join("original.txt")];
        let target = Target::Items(selected.clone());
        assert!(menu_target_is_current(
            Some(folder),
            &target,
            Some(folder),
            &selected
        ));
        assert!(!menu_target_is_current(
            Some(folder),
            &target,
            Some(folder),
            &[folder.join("replacement.txt")],
        ));
        assert!(!menu_target_is_current(
            Some(folder),
            &target,
            Some(Path::new(r"C:\elsewhere")),
            &selected,
        ));
        let background = Target::Background(folder.to_path_buf());
        assert!(menu_target_is_current(
            Some(folder),
            &background,
            Some(folder),
            &selected
        ));
        assert!(!menu_target_is_current(
            Some(folder),
            &background,
            Some(Path::new(r"C:\elsewhere")),
            &[],
        ));
    }

    #[test]
    fn delayed_menu_target_matching_does_not_accept_a_native_display_alias() {
        let folder = Path::new(r"C:\owned");
        let native = folder.join(OsString::from_wide(&[0xd800, b'x' as u16]));
        let alias = folder.join(OsString::from_wide(&[0xfffd, b'x' as u16]));
        let target = Target::Items(vec![native.clone()]);
        assert!(menu_target_is_current(
            Some(folder),
            &target,
            Some(folder),
            &[native]
        ));
        assert!(!menu_target_is_current(
            Some(folder),
            &target,
            Some(folder),
            &[alias]
        ));
        assert!(!menu_target_is_current(
            Some(folder),
            &target,
            Some(folder),
            &[]
        ));
    }
}
