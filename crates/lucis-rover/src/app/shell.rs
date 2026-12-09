use super::App;
use crate::shellmenu::{Reply, Request};

impl App {
    pub(crate) fn send_shell(&mut self, request: Request) {
        if let Err(error) = self.shell.send(request) {
            self.notify(error);
        }
    }

    pub(super) fn poll_shell(&mut self) -> Vec<String> {
        let mut update = self.shell.poll();
        if update.failed && (self.ops.quitting || self.ops.confirm_quit) {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because a Windows shell request failed. Check its outcome before retrying."
                    .into(),
            );
        }
        for reply in update.replies {
            if self.ops.quitting || self.ops.confirm_quit {
                self.cancel_quit();
                update.notices.push(
                    "Closing paused to handle the command chosen in the Windows shell menu.".into(),
                );
            }
            let previous_notice = self.notice.clone();
            match reply {
                Reply::Run(command) => self.run(command),
                Reply::OpenFolder(path) => self.open_folder(self.navigation.active, path),
            }
            if self.notice != previous_notice
                && let Some((notice, _)) = &self.notice
            {
                update.notices.push(notice.clone());
            }
        }
        update.notices
    }
}
