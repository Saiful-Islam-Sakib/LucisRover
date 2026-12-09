//! Application integration for bounded feature rendering and outcomes.

use super::{
    state::*,
    view::{self, Action},
};
use crate::{
    app::App,
    search::{FileKind, SearchRequest},
};
use egui::Ui;
use std::path::PathBuf;

impl App {
    pub(crate) fn restore_saved_searches(&mut self) -> Result<(), String> {
        let Some(contents) = crate::session::Session::read_config("saved-searches.json") else {
            return Ok(());
        };
        self.features.search.saved = serde_json::from_str(&contents)
            .map_err(|error| format!("Couldn't read saved searches: {error}"))?;
        Ok(())
    }

    fn write_saved_searches(&mut self) {
        match serde_json::to_string_pretty(&self.features.search.saved)
            .map_err(|error| format!("Couldn't serialize saved searches: {error}"))
            .and_then(|json| {
                crate::session::Session::write_config("saved-searches.json", &json)
                    .map_err(|error| format!("Couldn't save searches: {error}"))
            }) {
            Ok(()) => self.features.search.error = None,
            Err(error) => self.features.search.error = Some(error),
        }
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
        let root_name = PathBuf::from(f.root.trim())
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| f.root.clone());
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

    fn default_search_root(&self) -> String {
        self.current(self.navigation.active)
            .or_else(dirs::home_dir)
            .map(|path| crate::win::long_path(path).to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The drawer's contents, inside the right panel the app reserves while it's open.
    pub(crate) fn search_drawer(&mut self, ui: &mut Ui) {
        let current = self.default_search_root();
        for action in view::show(ui, &mut self.features.search, current) {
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
        let request = match options(&self.features.search.form).and_then(SearchRequest::new) {
            Ok(request) => request,
            Err(error) => {
                self.features.search.error = Some(error);
                return;
            }
        };
        let engines = crate::search::Engines {
            windows_search: self.preferences.settings.windows_search,
            everything: self.preferences.settings.everything_ipc,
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
