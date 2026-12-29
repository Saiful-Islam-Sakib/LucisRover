//! File-view selection and narrow routing of list outcomes.

use super::menus::{BgAction, Outcome, RowAction};
use crate::{app::App, ops_ui::RenameResult, settings::ViewMode, theme::Theme};
use egui::Ui;

impl App {
    pub(crate) fn file_view(&mut self, ui: &mut Ui, s: usize) {
        // A rename whose item is no longer listed here (navigated away, deleted) is dropped.
        if let Some(r) = &self.navigation.sides[s].rename
            && self.pane(s).find(&r.path).is_none()
            && !matches!(
                self.pane(s).state(),
                lucis_rover_core::pane::LoadState::Loading
            )
        {
            self.navigation.sides[s].rename = None;
        }
        let t = Theme::get(ui.ctx());
        if self.navigation.sides[s].tabs.active().view == ViewMode::Columns {
            self.column_view(ui, s);
        } else {
            self.file_list(ui, s, &t);
        }
    }

    /// The current folder's items in the tab's view mode (also the middle of column view).
    pub(crate) fn file_list(&mut self, ui: &mut Ui, s: usize, t: &Theme) {
        let scroll_to = self.pane_mut(s).take_scroll_request();
        let view = self.navigation.sides[s].tabs.active().view;
        let out = self.list_ui(ui, s, view, scroll_to, t);
        self.apply_outcome(s, out);
    }

    pub(super) fn apply_outcome(&mut self, s: usize, out: Outcome) {
        match out.rename {
            Some(RenameResult::Commit) => {
                self.commit_rename(s);
            }
            Some(RenameResult::Cancel) => self.navigation.sides[s].rename = None,
            None => {}
        }
        if !out.non_ascii.is_empty() {
            self.presentation.fonts.ensure(&self.ctx, &out.non_ascii);
        }
        if let Some(c) = out.columns {
            self.preferences.settings.detail_columns = Some(c);
        }
        if let Some(notice) = out.notice {
            self.notify(notice);
        }
        if let Some(p) = out.tip {
            self.request_folder_tip(&p);
        }
        if let Some(sort) = out.sort {
            self.set_sort(s, sort);
        }
        if out.drop.is_some() {
            self.navigation.drop_hover = out.drop;
        }
        if let Some(pos) = out.drag_start {
            self.begin_item_drag(s, pos);
        }
        if out.action.is_some() || out.menu.is_some() || out.background.is_some() {
            self.navigation.active = s;
        }
        match out.action {
            Some(RowAction::Click { pos, ctrl, shift }) => self.pane_mut(s).click(pos, ctrl, shift),
            Some(RowAction::Toggle(pos)) => self.pane_mut(s).click(pos, true, false),
            Some(RowAction::Activate(pos)) => {
                self.pane_mut(s).click(pos, false, false);
                self.activate(s);
            }
            Some(RowAction::Secondary(pos)) => self.pane_mut(s).ensure_selected(pos),
            Some(RowAction::NewTab(pos)) => {
                let p = self.pane(s).entry(pos).path.clone();
                self.open_tab(s, p, false);
            }
            Some(RowAction::SelectRange(start, len)) => {
                let pane = self.pane_mut(s);
                pane.click(start, false, false);
                if len > 1 {
                    pane.click(start + len - 1, false, true);
                }
            }
            Some(RowAction::ClearSelection) => self.pane_mut(s).clear_selection(),
            None => {}
        }
        match out.background {
            Some(BgAction::Cmd(c)) => self.run(c),
            Some(BgAction::Sort(v)) => self.set_sort(s, v),
            Some(BgAction::Group(g)) => self.set_group(s, g),
            Some(BgAction::View(v)) => self.set_view(s, v),
            None => {}
        }
        if let Some(cmd) = out.menu {
            self.menu_command(s, cmd);
        }
        if let Some(m) = out.tag {
            self.navigation.active = s;
            self.apply_tag_menu(s, m);
        }
        if let Some((r, place)) = out.plugin {
            self.navigation.active = s;
            self.run_plugin(&r, place);
        }
        if let Some(key) = out.plugin_column {
            let hidden = &mut self.preferences.settings.plugin_columns_hidden;
            match hidden.iter().position(|k| *k == key) {
                Some(i) => {
                    hidden.remove(i);
                }
                None => hidden.push(key),
            }
        }
    }
}
