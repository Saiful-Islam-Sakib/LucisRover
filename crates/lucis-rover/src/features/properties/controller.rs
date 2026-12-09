use super::{
    edits::Change,
    view::{self, Act},
};
use crate::app::{App, Mutation};
use std::path::PathBuf;

impl App {
    /// Opens our Properties window for the selection or current folder.
    pub(crate) fn open_properties(&mut self, paths: Vec<PathBuf>) {
        if let Err(error) = self
            .features
            .props
            .open(paths, &crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(super) fn change_properties(&mut self, change: Change) {
        let result = if let Some(reason) = self.mutation_reason(Mutation::Properties) {
            Err(reason.into())
        } else {
            self.features
                .props
                .submit(change, &crate::ui::repaint::wake(&self.ctx))
        };
        if let Err(error) = result {
            if let Some(window) = &mut self.features.props.window {
                window.message = Some(error.clone());
            }
            self.notify(error);
        }
    }

    pub(crate) fn poll_properties(&mut self) -> Vec<String> {
        let mut notices = self.features.props.poll();
        let wake = crate::ui::repaint::wake(&self.ctx);
        if let Some(completion) = self.features.props.poll_edit(&wake) {
            self.folder_sizes_changed(&completion.changes);
            self.refresh_changed_panes(&completion.changes, &[]);
            if completion.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
                self.cancel_quit();
                notices.push(format!(
                    "Closing paused because the Properties change for {} failed. Review its details before closing.",
                    completion.path.display()
                ));
            }
            if let Some(notice) = completion.notice {
                notices.push(notice);
            }
            self.finish_quit();
        }
        notices
    }
    pub(crate) fn props_window(&mut self, ctx: &egui::Context) {
        let Some((paths, act)) = view::show(ctx, &mut self.features.props) else {
            return;
        };

        match act {
            Act::Close => self.features.props.close(),
            Act::Refresh => self.open_properties(paths),
            Act::Windows => {
                use crate::shellmenu::{Request, Target};
                self.send_shell(Request::Verb {
                    target: Target::Items(paths),
                    verb: "properties",
                });
            }
            Act::Attr(flag, on) => self.change_properties(Change::Attr(flag, on)),
            Act::ApplyLinux => self.change_properties(Change::Linux),
            Act::Unblock => self.change_properties(Change::Unblock),
            Act::OpenTarget(directory) => {
                let side = self.navigation.active;
                self.navigate(side, directory);
            }
            Act::Copy(text) => {
                ctx.copy_text(text);
                self.notify("Copied.");
            }
        }
    }
}
