//! Virtual folders: saved search-box queries (a folder plus a query such as `ext:pdf dm:thisyear`
//! or `tag:red`). They're listed in the sidebar and open as a tab whose contents are the live
//! results, kept up to date from the file-name index, and come back with the tab after a restart.

use std::path::Path;

use egui::{Id, Modal, RichText, Sense, TextEdit, Ui};

use crate::app::App;
use crate::navtree::{self, Expand};
use crate::theme::{self, Theme, glyph};
use crate::ui::widgets::{ghost_button, primary_button};

use super::state::*;

impl App {
    /// "Save search": names the active tab's search so it can be reopened as a folder.
    pub(crate) fn save_search_dialog(&mut self, s: usize) {
        let tab = self.navigation.sides[s].tabs.active();
        let query = tab.search.text.trim().to_owned();
        let Some(folder) = tab
            .pane
            .current()
            .filter(|p| p.is_absolute())
            .map(Path::to_path_buf)
        else {
            self.notify("Open a folder and type a search first.");
            return;
        };
        if query.is_empty() {
            self.notify("Type a search in the search box first, then save it.");
            return;
        }
        let existing = self
            .features
            .search_folders
            .list
            .iter()
            .position(|f| f.folder == folder && f.query == query);
        let name = existing
            .map(|i| self.features.search_folders.list[i].name.clone())
            .unwrap_or_else(|| default_name(&query));
        self.features.search_folders.dialog = Some(Dialog {
            editing: existing,
            name,
            folder,
            query,
            focus: true,
            error: None,
        });
    }

    /// Shows saved search `i` in the active tab, or a new one.
    pub(crate) fn open_search_folder(&mut self, i: usize, new_tab: bool) {
        let Some(f) = self.features.search_folders.list.get(i).cloned() else {
            return;
        };
        if !f.folder.is_dir() {
            self.notify(format!(
                "\"{}\" searches {}, which isn't available.",
                f.name,
                f.folder.display()
            ));
            return;
        }
        let s = self.navigation.active;
        if new_tab {
            self.open_tab(s, f.folder.clone(), true);
        } else if self.current(s).as_deref() != Some(f.folder.as_path()) {
            self.navigate(s, f.folder.clone());
        }
        let tab = self.navigation.sides[s].tabs.active_mut();
        tab.search.clear();
        tab.search.text = f.query;
        tab.search.label = Some(f.name);
        tab.search.now();
    }

    pub(crate) fn search_folders_section(&mut self, ui: &mut Ui) -> Option<SfAction> {
        let t = Theme::get(ui.ctx());
        let active = &self.navigation.sides[self.navigation.active]
            .tabs
            .active()
            .search;
        let current = active.label.as_deref();
        let mut action = None;
        for (i, f) in self.features.search_folders.list.iter().enumerate() {
            let selected = current == Some(f.name.as_str());
            let (resp, _) = navtree::tree_row(
                ui,
                0,
                glyph::SEARCH,
                &f.name,
                selected,
                None,
                Expand::Leaf,
                false,
            );
            let resp = resp.interact(Sense::click()).on_hover_ui(|ui| {
                ui.label(RichText::new(&f.name).strong());
                ui.label(RichText::new(&f.query).monospace());
                ui.label(
                    RichText::new(format!("in {}", f.folder.display()))
                        .size(t.small())
                        .color(t.muted),
                );
            });
            if resp.middle_clicked() {
                action = Some(SfAction::NewTab(i));
            } else if resp.clicked() {
                action = Some(SfAction::Open(i));
            }
            resp.context_menu(|ui| {
                if ui.button(theme::mi("Open")).clicked() {
                    action = Some(SfAction::Open(i));
                }
                if ui.button(theme::mi("Open in new tab")).clicked() {
                    action = Some(SfAction::NewTab(i));
                }
                if ui.button(theme::mi("Rename or edit…")).clicked() {
                    action = Some(SfAction::Edit(i));
                }
                ui.separator();
                if ui.button(theme::mi("Remove saved search")).clicked() {
                    action = Some(SfAction::Remove(i));
                }
            });
        }
        action
    }

    pub(crate) fn search_folder_action(&mut self, a: SfAction) {
        match a {
            SfAction::Open(i) => self.open_search_folder(i, false),
            SfAction::NewTab(i) => self.open_search_folder(i, true),
            SfAction::Edit(i) => {
                if let Some(f) = self.features.search_folders.list.get(i) {
                    self.features.search_folders.dialog = Some(Dialog {
                        editing: Some(i),
                        name: f.name.clone(),
                        folder: f.folder.clone(),
                        query: f.query.clone(),
                        focus: true,
                        error: None,
                    });
                }
            }
            SfAction::Remove(i) => {
                if i < self.features.search_folders.list.len() {
                    let gone = self.features.search_folders.list.remove(i);
                    if let Err(e) = self.features.search_folders.save() {
                        self.notify(e);
                    }
                    self.relabel_tabs(&gone.name, None);
                }
            }
        }
    }

    /// Tabs showing a saved search follow its new name (or lose it).
    fn relabel_tabs(&mut self, old: &str, new: Option<&str>) {
        for side in &mut self.navigation.sides {
            for tab in side.tabs.iter_mut() {
                if tab.search.label.as_deref() == Some(old) {
                    tab.search.label = new.map(str::to_owned);
                }
            }
        }
    }

    pub(crate) fn search_folder_dialog(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(d) = &mut self.features.search_folders.dialog else {
            return;
        };
        let mut save = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let mut close = false;
        let r = Modal::new(Id::unique("search-folder")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(if d.editing.is_some() {
                "Saved search"
            } else {
                "Save search"
            });
            ui.label(
                RichText::new("Opens like a folder that always shows the current results.")
                    .color(t.muted),
            );
            ui.add_space(10.0);
            ui.label("Name");
            let name = ui.add(TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
            if std::mem::take(&mut d.focus) {
                name.request_focus();
            }
            ui.add_space(6.0);
            ui.label("Search");
            ui.add(
                TextEdit::singleline(&mut d.query)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY),
            );
            ui.label(
                RichText::new(format!("In {} and everything below it", d.folder.display()))
                    .size(t.small())
                    .color(t.muted),
            );
            if let Some(e) = &d.error {
                ui.add_space(4.0);
                ui.label(RichText::new(e).color(t.danger));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if primary_button(ui, &t, glyph::CHECK, "Save").clicked() {
                    save = true;
                }
                if ghost_button(ui, &t, None, "Cancel", false).clicked() {
                    close = true;
                }
            });
        });
        if r.should_close() {
            close = true;
        }
        if save {
            let name = d.name.trim().to_owned();
            let query = d.query.trim().to_owned();
            let clash = self
                .features
                .search_folders
                .list
                .iter()
                .enumerate()
                .any(|(i, f)| f.name == name && Some(i) != d.editing);
            d.error = if name.is_empty() || query.is_empty() {
                Some("Give it a name and a search.".into())
            } else if clash {
                Some("There's already a saved search with that name.".into())
            } else {
                None
            };
            if d.error.is_none() {
                let entry = SearchFolder {
                    name: name.clone(),
                    folder: d.folder.clone(),
                    query: query.clone(),
                };
                let old = match d.editing {
                    Some(i) if i < self.features.search_folders.list.len() => Some(
                        std::mem::replace(&mut self.features.search_folders.list[i], entry),
                    ),
                    _ => {
                        self.features.search_folders.list.push(entry);
                        None
                    }
                };
                self.features.search_folders.dialog = None;
                if let Err(e) = self.features.search_folders.save() {
                    self.notify(e);
                }
                match old {
                    Some(old) => {
                        self.relabel_tabs(&old.name, Some(&name));
                        // An edited query re-runs in the tabs showing it.
                        for side in &mut self.navigation.sides {
                            for tab in side.tabs.iter_mut() {
                                if tab.search.label.as_deref() == Some(name.as_str())
                                    && tab.search.text != query
                                {
                                    tab.search.text = query.clone();
                                    tab.search.now();
                                }
                            }
                        }
                    }
                    None => {
                        let s = self.navigation.active;
                        let tab = self.navigation.sides[s].tabs.active_mut();
                        if tab.search.text.trim() == query {
                            tab.search.label = Some(name.clone());
                        }
                        self.notify(format!("Saved \"{name}\" under Searches in the sidebar."));
                    }
                }
                return;
            }
        }
        if close {
            self.features.search_folders.dialog = None;
        }
    }
}
