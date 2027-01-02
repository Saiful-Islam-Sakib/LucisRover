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

    /// Shows Search in files results as a results page in the tab that started the search (the
    /// active tab if that one was closed), in the folder that was searched. Later results are
    /// added while the tab still shows the page.
    pub(crate) fn show_search_results(&mut self) {
        let Some(found) = self.features.search.take_found() else {
            return;
        };
        let side = found.side.min(1);
        if !found.first {
            if let Some(tab) = self.navigation.sides[side]
                .tabs
                .iter_mut()
                .find(|tab| tab.id == found.tab)
                && tab.search.files.as_deref() == Some(found.root.as_path())
                && tab.pane.is_results()
            {
                tab.pane.append_results(found.entries, found.elapsed);
            }
            return;
        }
        let tabs = &mut self.navigation.sides[side].tabs;
        let index = tabs
            .iter()
            .position(|tab| tab.id == found.tab)
            .unwrap_or_else(|| tabs.active_index());
        let active = index == tabs.active_index();
        let here =
            tabs.iter().nth(index).and_then(|tab| tab.pane.current()) == Some(found.root.as_path());
        if !here {
            if active {
                self.navigate(side, found.root.clone());
            } else if let Some(tab) = self.navigation.sides[side].tabs.iter_mut().nth(index) {
                tab.archive = None;
                tab.pane.navigate(found.root.clone());
            }
        }
        let Some(tab) = self.navigation.sides[side].tabs.iter_mut().nth(index) else {
            return;
        };
        // `navigate` may have opened the folder elsewhere (a drive outside the app).
        if tab.pane.current() != Some(found.root.as_path()) {
            return;
        }
        tab.search.clear();
        tab.search.label = Some(found.label);
        tab.search.content_terms = found.content_terms;
        tab.search.files = Some(found.root);
        tab.pane.show_results(found.entries, found.elapsed);
    }

    /// For "Open results in: New tab": the tab on `side` still showing Search in files results,
    /// or else a new tab at `root`; either becomes the active tab.
    fn search_results_tab(&mut self, side: usize, root: PathBuf) -> u64 {
        let tabs = &mut self.navigation.sides[side].tabs;
        let shown = tabs
            .iter()
            .position(|tab| tab.search.files.is_some() && tab.pane.is_results());
        match shown {
            Some(index) => tabs.activate(index),
            None => self.open_tab(side, root, true),
        }
        // A folder opened outside the app leaves the active tab to show the results.
        self.navigation.sides[side].tabs.active().id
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
        let shown = self.navigation.sides.iter().any(|side| {
            side.tabs
                .iter()
                .any(|tab| tab.search.files.is_some() && tab.pane.is_results())
        });
        for action in view::show(ui, &mut self.features.search, current, label, shown) {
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
        }
    }

    fn start_search(&mut self) {
        self.features.search.filters_collapsed = true;
        if self.features.search.running() {
            return;
        }
        let current = self.default_search_root();
        let search = &mut self.features.search;
        let mut request = match request(&search.form, current) {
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
        request.limit = self.preferences.settings.files_search_limit;
        let side = self.navigation.active;
        let tab = if self.preferences.settings.files_search_new_tab {
            self.search_results_tab(side, request.root.clone())
        } else {
            self.navigation.sides[side].tabs.active().id
        };
        let target = Found::target(&self.features.search.form, request.root.clone(), side, tab);
        if let Err(error) = self.features.search.start(
            request,
            engines,
            target,
            &crate::ui::repaint::wake(&self.ctx),
        ) {
            self.features.search.error = Some(error);
        }
    }
}
