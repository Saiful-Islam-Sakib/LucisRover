//! Application integration for the feature's bounded state and view outcomes.

use super::{
    state::*,
    view::{self, EditorAction},
};
use crate::{
    app::App,
    tags::{self, PALETTE},
};
use egui::Ui;
use std::path::PathBuf;

impl App {
    pub(crate) fn apply_tag_menu(&mut self, s: usize, m: TagMenu) {
        let selection = |app: &Self, path: &PathBuf| {
            let sel = app.selected_paths(s);
            if sel.contains(path) {
                sel
            } else {
                vec![path.clone()]
            }
        };
        match m {
            TagMenu::Toggle { tag, on, path } => {
                let paths = selection(self, &path);
                self.features.tags.set(&paths, &tag, on);
            }
            TagMenu::New(path) => {
                let apply_to = selection(self, &path);
                self.open_tag_editor(None, apply_to);
            }
        }
    }

    pub(crate) fn open_tag_editor(&mut self, tag: Option<&str>, apply_to: Vec<PathBuf>) {
        let def = tag.and_then(|n| self.features.tags.def(n)).cloned();
        let taken: Vec<[u8; 3]> = self
            .features
            .tags
            .defs
            .iter()
            .filter_map(|d| d.color)
            .collect();
        let color = match &def {
            Some(d) => d.color,
            None => PALETTE.iter().map(|p| p.1).find(|c| !taken.contains(c)),
        };
        self.presentation.tag_editor = Some(TagEditor {
            original: def.as_ref().map(|d| d.name.clone()),
            name: def.map(|d| d.name).unwrap_or_default(),
            color,
            apply_to,
            error: None,
            focus: 3,
        });
    }

    /// Shows everything tagged `name` in the active tab, through the search box.
    pub(crate) fn show_tag(&mut self, name: &str) {
        let s = self.navigation.active;
        let real = self
            .current(s)
            .is_some_and(|p| p.is_absolute() && p.is_dir());
        if !real && let Some(home) = dirs::home_dir() {
            self.navigate(s, home);
        }
        let tab = self.navigation.sides[s].tabs.active_mut();
        tab.search.text = tags::query_for(name);
        tab.search.now();
    }

    pub(crate) fn tag_editor_window(&mut self, ctx: &egui::Context) {
        let Some(ed) = &mut self.presentation.tag_editor else {
            return;
        };
        let Some(action) = view::editor(ctx, ed) else {
            return;
        };
        if matches!(action, EditorAction::Close) {
            self.presentation.tag_editor = None;
            return;
        }
        if matches!(action, EditorAction::Delete)
            && let Some(ed) = self.presentation.tag_editor.take()
        {
            if let Some(old) = ed.original {
                self.features.tags.delete(&old);
            }
            return;
        }
        if !matches!(action, EditorAction::Save) {
            return;
        }
        let Some(ed) = &mut self.presentation.tag_editor else {
            return;
        };
        if let Err(error) = ed.save(&mut self.features.tags) {
            ed.error = Some(error);
            return;
        }
        self.presentation.tag_editor = None;
    }

    /// The sidebar's TAGS section.
    pub(crate) fn tags_section(&self, ui: &mut Ui) -> Option<TagSide> {
        let s = self.navigation.active;
        let showing = {
            let text = &self.navigation.sides[s].tabs.active().search.text;
            text.trim().to_owned()
        };

        view::section(ui, &self.features.tags, &showing)
    }

    pub(crate) fn apply_tag_side(&mut self, a: TagSide) {
        match a {
            TagSide::Show(n) => self.show_tag(&n),
            TagSide::Edit(n) => self.open_tag_editor(Some(&n), Vec::new()),
            TagSide::Delete(n) => self.features.tags.delete(&n),
            TagSide::New => self.open_tag_editor(None, Vec::new()),
        }
    }
}
