//! Application integration for the feature's bounded state and view outcomes.

use super::view::{self, Action};
use crate::app::App;

impl App {
    pub(crate) fn open_quick_look(&mut self) {
        let path = self
            .pane(self.navigation.active)
            .cursor_entry()
            .map(|entry| entry.path.clone())
            .or_else(|| {
                self.pane(self.navigation.active)
                    .selected_entries()
                    .next()
                    .map(|entry| entry.path.clone())
            });
        let Some(path) = path else {
            self.notify("Select a file or folder to preview.");
            return;
        };
        self.features
            .preview
            .request(path, self.features.plugins.active.clone(), &self.ctx);
    }

    pub(crate) fn preview_window(&mut self, ctx: &egui::Context) {
        let actions = view::show(
            ctx,
            &mut self.features.preview,
            &self.features.plugins.active,
            &self.preferences.settings.table_layouts,
        );
        for action in actions {
            match action {
                Action::Open(path, true) => self.navigate(self.navigation.active, path),
                Action::Open(path, false) => self.open_files(vec![path]),
                Action::Web(url) => ctx.open_url(egui::OpenUrl::new_tab(url.to_string())),
                Action::Report(error) => self.notify(error),
                Action::TableLayout(path, layout) => {
                    let layouts = &mut self.preferences.settings.table_layouts;
                    layouts.retain(|(p, _)| *p != path);
                    layouts.insert(0, (path, layout));
                    layouts.truncate(crate::settings::TABLE_LAYOUTS);
                }
            }
        }
    }
}
