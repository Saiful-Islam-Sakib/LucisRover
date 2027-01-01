//! Application integration for bounded feature rendering and outcomes.

use super::{
    state::*,
    view::{self, Action},
};
use crate::{app::App, search::FileKind};
use egui::Ui;
use std::path::PathBuf;

impl App {
    fn write_saved_searches(&mut self) {
        self.features.search.error = None;
        self.save_search_configuration();
    }

    fn save_current_search(&mut self) {
        let f = &self.features.search.form;
        let query = [f.name_pattern.trim(), f.content_pattern.trim()]
            .into_iter()
            .find(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| (f.kind != FileKind::Any).then(|| f.kind.label().to_owned()));
        let Some(query) = query else {
            self.features.search.error =
                Some("Enter something to search for before saving.".into());
            return;
        };
        let root = f.root.value();
        let root_name = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| f.root.text().to_owned());
        let saved = SavedSearch {
            label: format!("{query} · {root_name}"),
            form: f.clone(),
        };
        self.features
            .search
            .saved
            .retain(|entry| entry.form != saved.form);
        self.features.search.saved.push(saved);
        if self.features.search.saved.len() > 50 {
            self.features.search.saved.remove(0);
        }
        self.write_saved_searches();
    }

    pub(crate) fn open_search(&mut self) {
        self.features.search.toggle(self.default_search_root());
    }

    fn default_search_root(&self) -> PathBuf {
        self.current(self.navigation.active)
            .or_else(dirs::home_dir)
            .map(crate::win::long_path)
            .unwrap_or_default()
    }

    /// The drawer's contents, inside the right panel the app reserves while it's open.
    pub(crate) fn search_drawer(&mut self, ui: &mut Ui) {
        let current = self.default_search_root();
        let label = if self.current(self.navigation.active).is_some() {
            "current folder"
        } else {
            "Home folder"
        };
        for action in view::show(ui, &mut self.features.search, current, label) {
            self.search_action(action);
        }
    }

    fn search_action(&mut self, action: Action) {
        match action {
            Action::Start => self.start_search(),
            Action::Cancel => self.features.search.stop(),
            Action::Close => self.features.search.close(),
            Action::Reset => {
                let root = std::mem::take(&mut self.features.search.form.root);
                self.features.search.form = Form {
                    root,
                    ..Form::default()
                };
                self.features.search.error = None;
            }
            Action::Save => self.save_current_search(),
            Action::Load(form) => {
                self.features.search.form = form;
                self.features.search.error = None;
                self.start_search();
            }
            Action::Forget(i) => {
                if i < self.features.search.saved.len() {
                    self.features.search.saved.remove(i);
                    self.write_saved_searches();
                }
            }
            Action::Open(path, is_dir) => {
                if is_dir {
                    self.navigate(self.navigation.active, path);
                } else {
                    self.open_files(vec![path]);
                }
            }
            Action::Reveal(path) => {
                if let Some(dir) = path.parent() {
                    let s = self.navigation.active;
                    self.navigation.sides[s].address = None;
                    self.pane_mut(s).navigate_selecting(dir.to_path_buf(), path);
                }
            }
            Action::CopyPath(path) => self.ctx.copy_text(path.display().to_string()),
        }
    }

    fn start_search(&mut self) {
        self.features.search.filters_collapsed = true;
        if self.features.search.running() {
            return;
        }
        let current = self.default_search_root();
        let search = &mut self.features.search;
        let request = match request(&search.form, current) {
            Ok(request) => {
                search.invalid = None;
                request
            }
            Err((field, message)) => {
                if matches!(field, Field::Dates | Field::Sizes) {
                    search.filters_collapsed = false;
                }
                search.error = None;
                search.invalid = Some(Invalid {
                    field,
                    message,
                    form: search.form.clone(),
                });
                return;
            }
        };
        let engines = crate::search::Engines {
            windows_search: self.preferences.settings.windows_search
                && self
                    .services
                    .components
                    .state
                    .windows_search
                    .as_ref()
                    .is_some_and(Result::is_ok),
            everything: self.preferences.settings.everything_ipc
                && crate::tools::ready(
                    &self.services.components.state,
                    crate::tools::Comp::Everything,
                ),
            content: self.services.content.shared().cloned(),
            ..crate::search::Engines::default()
        };
        if let Err(error) =
            self.features
                .search
                .start(request, engines, &crate::ui::repaint::wake(&self.ctx))
        {
            self.features.search.error = Some(error);
        }
    }
}
