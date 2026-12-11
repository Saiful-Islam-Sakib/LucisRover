//! Application integration for the feature's bounded state and view outcomes.

use super::{
    state::*,
    view::{self, DialogAction},
};
use crate::app::App;
use egui::{Rect, Ui};
use lucis_rover_core::tabs::TabSet;

impl App {
    /// The current tabs as a layout.
    pub(crate) fn capture_layout(&self) -> Layout {
        Layout {
            sides: self
                .navigation
                .sides
                .iter()
                .map(|s| WsSide {
                    tabs: s
                        .tabs
                        .iter()
                        .filter_map(|t| {
                            t.persisted_path().map(|path| WsTab {
                                path,
                                view: Some(t.view),
                                archive: t
                                    .archive
                                    .as_ref()
                                    .and_then(|archive| archive.location())
                                    .cloned(),
                            })
                        })
                        .collect(),
                    active: s.tabs.active_index(),
                })
                .collect(),
            split: self.navigation.split,
            split_ratio: self.navigation.split_ratio,
            active_side: self.navigation.active,
        }
    }

    fn apply_layout(&mut self, l: &Layout) {
        let home = dirs::home_dir().unwrap_or_else(lucis_rover_core::path::this_pc);
        for i in 0..2 {
            let st = l.sides.get(i).cloned().unwrap_or_default();
            let tabs: Vec<_> = st
                .tabs
                .into_iter()
                .map(|t| {
                    let mut tab = self.restored_tab(t.path.clone(), t.archive.as_ref());
                    if let Some(v) = t.view {
                        tab.view = v;
                        tab.view_for = Some(t.path);
                    }
                    tab
                })
                .collect();
            let set = match TabSet::from_vec(tabs, st.active) {
                Some(s) => s,
                None => TabSet::new(self.make_tab(home.clone(), true)),
            };
            let side = &mut self.navigation.sides[i];
            side.tabs = set;
            side.address = None;
            side.rename = None;
        }
        self.navigation.split = l.split;
        if (0.1..=0.9).contains(&l.split_ratio) {
            self.navigation.split_ratio = l.split_ratio;
        }
        self.navigation.active = if l.split { l.active_side.min(1) } else { 0 };
    }

    /// Keeps the open workspace in step with the tabs (called with the session save).
    pub(crate) fn autosave_workspace(&mut self) {
        if self.features.workspaces.current.is_some() {
            let l = self.capture_layout();
            self.features.workspaces.update_current(l);
        }
    }

    pub(crate) fn open_workspace(&mut self, name: &str) {
        if self.features.workspaces.is_current(name) {
            return;
        }
        let Some(target) = self.features.workspaces.get(name).cloned() else {
            return;
        };
        let now = self.capture_layout();
        if self.features.workspaces.current.is_some() {
            self.features.workspaces.update_current(now);
        } else {
            self.features.workspaces.previous = Some(now);
        }
        self.apply_layout(&target.layout);
        self.features.workspaces.current = Some(target.name.clone());
        self.notify(format!("Workspace \"{}\"", target.name));
    }

    /// Leaves the open workspace, bringing back the tabs from before it (if any).
    pub(crate) fn close_workspace(&mut self) {
        if self.features.workspaces.current.is_none() {
            return;
        }
        self.autosave_workspace();
        self.features.workspaces.current = None;
        if let Some(prev) = self.features.workspaces.previous.take() {
            self.apply_layout(&prev);
        }
    }

    fn restore_previous(&mut self) {
        let Some(prev) = self.features.workspaces.previous.take() else {
            return;
        };
        self.autosave_workspace();
        self.features.workspaces.current = None;
        self.apply_layout(&prev);
    }

    pub(crate) fn open_workspace_by_number(&mut self, n: usize) {
        match self.features.workspaces.list.get(n).map(|w| w.name.clone()) {
            Some(name) => self.open_workspace(&name),
            None => self.notify(format!("No workspace uses Alt+Shift+{}", n + 1)),
        }
    }

    pub(crate) fn ws_action(&mut self, a: WsAction) {
        match a {
            WsAction::Open(n) => self.open_workspace(&n),
            WsAction::SaveAs => self.ws_dialog(None),
            WsAction::Rename(n) => self.ws_dialog(Some(n)),
            WsAction::Delete(n) => self.features.workspaces.delete(&n),
            WsAction::Previous => self.restore_previous(),
            WsAction::Close => self.close_workspace(),
        }
    }

    pub(crate) fn ws_dialog(&mut self, rename: Option<String>) {
        let name = match &rename {
            Some(n) => n.clone(),
            None => {
                let mut i = self.features.workspaces.list.len() + 1;
                loop {
                    let n = format!("Workspace {i}");
                    if self.features.workspaces.get(&n).is_none() {
                        break n;
                    }
                    i += 1;
                }
            }
        };
        self.presentation.ws_dialog = Some(WsDialog {
            rename,
            name,
            error: None,
            focus: 3,
        });
    }

    pub(crate) fn ws_dialog_window(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.presentation.ws_dialog else {
            return;
        };
        let Some(action) = view::dialog(ctx, d) else {
            return;
        };
        if matches!(action, DialogAction::Close) {
            self.presentation.ws_dialog = None;
            return;
        }
        if !matches!(action, DialogAction::Save) {
            return;
        }
        let Some((name, rename)) = self
            .presentation
            .ws_dialog
            .as_ref()
            .map(|d| (d.name.trim().to_owned(), d.rename.clone()))
        else {
            return;
        };
        let set_error = |app: &mut Self, e: String| {
            if let Some(d) = &mut app.presentation.ws_dialog {
                d.error = Some(e);
            }
        };
        if name.is_empty() {
            set_error(self, "Type a name for the workspace.".into());
            return;
        }
        let ok = match &rename {
            Some(old) => self.features.workspaces.rename(old, &name),
            None => {
                let layout = self.capture_layout();
                let ok = self.features.workspaces.add(&name, layout);
                if ok {
                    // Saving the loose tabs makes them the workspace, so nothing to go back to.
                    if self.features.workspaces.current.is_some() {
                        self.autosave_workspace();
                    } else {
                        self.features.workspaces.previous = None;
                    }
                    self.features.workspaces.current = Some(name.clone());
                }
                ok
            }
        };
        if !ok {
            set_error(
                self,
                format!("There's already a workspace called \"{name}\"."),
            );
            return;
        }
        self.presentation.ws_dialog = None;
    }

    /// The workspace switcher in the title bar (over the sidebar). Shows the open workspace's
    /// name, or the app name when none is open.
    pub(crate) fn ws_switcher(&mut self, ui: &mut Ui, rect: Rect) {
        if let Some(action) = view::switcher(
            ui,
            &self.features.workspaces,
            rect,
            crate::win::is_elevated(),
        ) {
            self.ws_action(action);
        }
    }

    /// The sidebar's WORKSPACES section.
    pub(crate) fn workspaces_section(&self, ui: &mut Ui) -> Option<WsAction> {
        view::section(ui, &self.features.workspaces)
    }
}
