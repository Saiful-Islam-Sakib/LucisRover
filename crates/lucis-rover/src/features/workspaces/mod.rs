//! Workspaces: named sets of tabs (both panes, split, view modes). The open workspace follows
//! every tab change (autosave), so switching away and back returns to where you left off. Tabs
//! that weren't in a workspace are kept as "Previous tabs" when you switch, so nothing is lost.
//! Stored in `workspaces.json`.

use std::path::PathBuf;

use egui::{FontId, Id, Modal, Pos2, Rect, RichText, Sense, TextEdit, Ui, Vec2};
use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::session::Session;
use crate::settings::ViewMode;
use crate::theme::{self, Theme, glyph};
use lucis_rover_core::tabs::TabSet;

pub const FILE: &str = "workspaces.json";
/// Alt+Shift+1..9 opens the first nine workspaces.
pub const SHORTCUTS: usize = 9;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WsTab {
    pub path: PathBuf,
    #[serde(default)]
    pub view: Option<ViewMode>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WsSide {
    pub tabs: Vec<WsTab>,
    pub active: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub sides: Vec<WsSide>,
    pub split: bool,
    pub split_ratio: f32,
    pub active_side: usize,
}

impl Layout {
    fn tab_count(&self) -> usize {
        self.sides
            .iter()
            .take(if self.split { 2 } else { 1 })
            .map(|s| s.tabs.len())
            .sum()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    pub layout: Layout,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspaces {
    pub version: u32,
    pub list: Vec<Workspace>,
    /// The open workspace; `None` when the tabs don't belong to one.
    pub current: Option<String>,
    /// The tabs that were open before switching into a workspace.
    pub previous: Option<Layout>,
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Workspaces {
    pub const VERSION: u32 = 1;

    pub fn load() -> Self {
        let mut w: Self = Session::read_config(FILE)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        w.version = Self::VERSION;
        if w.current.as_deref().is_some_and(|c| w.get(c).is_none()) {
            w.current = None;
        }
        w
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn save_json(json: &str) -> std::io::Result<()> {
        Session::write_config(FILE, json)
    }

    pub fn get(&self, name: &str) -> Option<&Workspace> {
        self.list.iter().find(|w| same(&w.name, name))
    }

    fn get_mut(&mut self, name: &str) -> Option<&mut Workspace> {
        self.list.iter_mut().find(|w| same(&w.name, name))
    }

    /// Stores `layout` in the open workspace (no-op when none is open).
    pub fn update_current(&mut self, layout: Layout) {
        if let Some(c) = self.current.clone()
            && let Some(w) = self.get_mut(&c)
        {
            w.layout = layout;
        }
    }

    /// Adds a workspace; false if the name is taken.
    pub fn add(&mut self, name: &str, layout: Layout) -> bool {
        if self.get(name).is_some() {
            return false;
        }
        self.list.push(Workspace {
            name: name.to_owned(),
            layout,
        });
        true
    }

    pub fn rename(&mut self, old: &str, new: &str) -> bool {
        if !same(old, new) && self.get(new).is_some() {
            return false;
        }
        let Some(w) = self.get_mut(old) else {
            return false;
        };
        w.name = new.to_owned();
        if self.current.as_deref().is_some_and(|c| same(c, old)) {
            self.current = Some(new.to_owned());
        }
        true
    }

    pub fn delete(&mut self, name: &str) {
        self.list.retain(|w| !same(&w.name, name));
        if self.current.as_deref().is_some_and(|c| same(c, name)) {
            self.current = None;
        }
    }

    pub fn is_current(&self, name: &str) -> bool {
        self.current.as_deref().is_some_and(|c| same(c, name))
    }
}

/// The name dialog for saving or renaming a workspace.
pub(crate) struct WsDialog {
    /// `None` saves the current tabs as a new workspace.
    rename: Option<String>,
    name: String,
    error: Option<String>,
    focus: u8,
}

/// What the workspace menu or sidebar asked for.
pub(crate) enum WsAction {
    Open(String),
    SaveAs,
    Rename(String),
    Delete(String),
    Previous,
    Close,
}

impl App {
    /// The current tabs as a layout.
    pub(crate) fn capture_layout(&self) -> Layout {
        Layout {
            sides: self
                .sides
                .iter()
                .map(|s| WsSide {
                    tabs: s
                        .tabs
                        .iter()
                        .filter_map(|t| {
                            t.path().map(|p| WsTab {
                                path: p.to_path_buf(),
                                view: Some(t.view),
                            })
                        })
                        .collect(),
                    active: s.tabs.active_index(),
                })
                .collect(),
            split: self.split,
            split_ratio: self.split_ratio,
            active_side: self.active,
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
                    let mut tab = self.make_tab(t.path.clone(), true);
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
            let side = &mut self.sides[i];
            side.tabs = set;
            side.address = None;
            side.rename = None;
        }
        self.split = l.split;
        if (0.1..=0.9).contains(&l.split_ratio) {
            self.split_ratio = l.split_ratio;
        }
        self.active = if l.split { l.active_side.min(1) } else { 0 };
    }

    /// Keeps the open workspace in step with the tabs (called with the session save).
    pub(crate) fn autosave_workspace(&mut self) {
        if self.workspaces.current.is_some() {
            let l = self.capture_layout();
            self.workspaces.update_current(l);
        }
    }

    pub(crate) fn open_workspace(&mut self, name: &str) {
        if self.workspaces.is_current(name) {
            return;
        }
        let Some(target) = self.workspaces.get(name).cloned() else {
            return;
        };
        let now = self.capture_layout();
        if self.workspaces.current.is_some() {
            self.workspaces.update_current(now);
        } else {
            self.workspaces.previous = Some(now);
        }
        self.apply_layout(&target.layout);
        self.workspaces.current = Some(target.name.clone());
        self.notify(format!("Workspace \"{}\"", target.name));
    }

    /// Leaves the open workspace, bringing back the tabs from before it (if any).
    pub(crate) fn close_workspace(&mut self) {
        if self.workspaces.current.is_none() {
            return;
        }
        self.autosave_workspace();
        self.workspaces.current = None;
        if let Some(prev) = self.workspaces.previous.take() {
            self.apply_layout(&prev);
        }
    }

    fn restore_previous(&mut self) {
        let Some(prev) = self.workspaces.previous.take() else {
            return;
        };
        self.autosave_workspace();
        self.workspaces.current = None;
        self.apply_layout(&prev);
    }

    pub(crate) fn open_workspace_by_number(&mut self, n: usize) {
        match self.workspaces.list.get(n).map(|w| w.name.clone()) {
            Some(name) => self.open_workspace(&name),
            None => self.notify(format!("No workspace uses Alt+Shift+{}", n + 1)),
        }
    }

    pub(crate) fn ws_action(&mut self, a: WsAction) {
        match a {
            WsAction::Open(n) => self.open_workspace(&n),
            WsAction::SaveAs => self.ws_dialog(None),
            WsAction::Rename(n) => self.ws_dialog(Some(n)),
            WsAction::Delete(n) => self.workspaces.delete(&n),
            WsAction::Previous => self.restore_previous(),
            WsAction::Close => self.close_workspace(),
        }
    }

    pub(crate) fn ws_dialog(&mut self, rename: Option<String>) {
        let name = match &rename {
            Some(n) => n.clone(),
            None => {
                let mut i = self.workspaces.list.len() + 1;
                loop {
                    let n = format!("Workspace {i}");
                    if self.workspaces.get(&n).is_none() {
                        break n;
                    }
                    i += 1;
                }
            }
        };
        self.ws_dialog = Some(WsDialog {
            rename,
            name,
            error: None,
            focus: 3,
        });
    }

    pub(crate) fn ws_dialog_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(d) = &mut self.ws_dialog else {
            return;
        };
        let mut save = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let mut close = false;
        let renaming = d.rename.is_some();
        let r = Modal::new(Id::unique("ws-dialog")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(if renaming {
                "Rename workspace"
            } else {
                "Save tabs as workspace"
            });
            if !renaming {
                ui.label(
                    RichText::new(
                        "Your tabs in both panes are saved, and the workspace keeps up with \
                         changes while it's open.",
                    )
                    .color(t.muted),
                );
            }
            ui.add_space(12.0);
            ui.label(RichText::new("Name").color(t.muted));
            let field = ui.add(
                TextEdit::singleline(&mut d.name)
                    .hint_text("e.g. Client work, Photos")
                    .desired_width(f32::INFINITY),
            );
            if d.focus > 0 {
                field.request_focus();
                if d.focus == 3 {
                    let id = field.id;
                    if let Some(mut st) = TextEdit::load_state(ui.ctx(), id) {
                        let n = d.name.chars().count();
                        st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(n),
                        )));
                        st.store(ui.ctx(), id);
                    }
                }
                d.focus -= 1;
            }
            if field.changed() {
                d.error = None;
            }
            if let Some(e) = &d.error {
                ui.add_space(8.0);
                ui.label(RichText::new(e).color(t.danger));
            }
            ui.add_space(16.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui::widgets::ghost_button(ui, &t, None, "Cancel", false).clicked() {
                    close = true;
                }
                ui.add_space(6.0);
                if crate::ui::widgets::primary_button(
                    ui,
                    &t,
                    glyph::CHECK,
                    if renaming { "Rename" } else { "Save" },
                )
                .clicked()
                {
                    save = true;
                }
            });
        });
        if close || r.should_close() {
            self.ws_dialog = None;
            return;
        }
        if !save {
            return;
        }
        let Some((name, rename)) = self
            .ws_dialog
            .as_ref()
            .map(|d| (d.name.trim().to_owned(), d.rename.clone()))
        else {
            return;
        };
        let set_error = |app: &mut Self, e: String| {
            if let Some(d) = &mut app.ws_dialog {
                d.error = Some(e);
            }
        };
        if name.is_empty() {
            set_error(self, "Type a name for the workspace.".into());
            return;
        }
        let ok = match &rename {
            Some(old) => self.workspaces.rename(old, &name),
            None => {
                let layout = self.capture_layout();
                let ok = self.workspaces.add(&name, layout);
                if ok {
                    // Saving the loose tabs makes them the workspace, so nothing to go back to.
                    if self.workspaces.current.is_some() {
                        self.autosave_workspace();
                    } else {
                        self.workspaces.previous = None;
                    }
                    self.workspaces.current = Some(name.clone());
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
        self.ws_dialog = None;
    }

    /// The workspace switcher in the title bar (over the sidebar). Shows the open workspace's
    /// name, or the app name when none is open.
    pub(crate) fn ws_switcher(&mut self, ui: &mut Ui, rect: Rect) {
        let t = Theme::get(ui.ctx());
        let label = self
            .workspaces
            .current
            .clone()
            .unwrap_or_else(|| "Lucis Rover".to_owned());
        let font = FontId::proportional(t.small() + 1.0);
        let text_w = theme::galley(ui, &label, font.clone(), t.muted, rect.width() - 60.0)
            .size()
            .x;
        let hit = Rect::from_min_size(
            Pos2::new(rect.left() - 6.0, rect.center().y - 14.0),
            Vec2::new((text_w + 58.0).min(rect.width()), 28.0),
        );
        let resp = ui.interact(hit, Id::unique("ws-switcher"), Sense::click());
        if resp.hovered() || resp.is_pointer_button_down_on() {
            theme::gloss_fill(ui.painter(), hit, t.round(6.0, hit.height()), t.hover, &t);
        }
        let open = self.workspaces.current.is_some();
        theme::paint_glyph(
            ui,
            Pos2::new(rect.left() + 8.0, rect.center().y),
            if open { WORKSPACE } else { glyph::FOLDER_FILL },
            16.0,
            t.accent,
        );
        let text_rect = Rect::from_x_y_ranges(
            rect.left() + 25.0..=rect.left() + 25.0 + text_w + 1.0,
            rect.y_range(),
        );
        theme::paint_text(
            ui,
            text_rect,
            &label,
            font,
            if open { t.text } else { t.muted },
            false,
        );
        theme::paint_glyph(
            ui,
            Pos2::new(text_rect.right() + 12.0, rect.center().y + 1.0),
            glyph::CHEVRON_DOWN,
            8.0,
            t.faint,
        );
        if crate::win::is_elevated() && text_rect.right() + 90.0 <= rect.right() {
            // Like Explorer's "(Administrator)", so an elevated window is never mistaken.
            let x = text_rect.right() + 24.0;
            let pill =
                Rect::from_min_size(Pos2::new(x, rect.center().y - 10.0), Vec2::new(66.0, 20.0));
            ui.painter()
                .rect_filled(pill, 10, t.warn.gamma_multiply(0.22));
            theme::paint_glyph(
                ui,
                Pos2::new(pill.left() + 11.0, pill.center().y),
                glyph::SHIELD,
                11.0,
                t.warn,
            );
            ui.painter().text(
                Pos2::new(pill.left() + 21.0, pill.center().y),
                egui::Align2::LEFT_CENTER,
                "Admin",
                FontId::proportional(t.small() - 0.5),
                t.warn,
            );
            ui.interact(pill, Id::unique("admin-pill"), Sense::hover())
                .on_hover_text("This window runs as administrator: file changes aren't limited by your normal permissions");
        }
        let resp = resp.on_hover_text("Workspaces (Alt+Shift+1…9)");
        let mut action = None;
        egui::Popup::menu(&resp)
            .width(260.0)
            .show(|ui| self.ws_menu(ui, &mut action));
        if let Some(a) = action {
            self.ws_action(a);
        }
    }

    fn ws_menu(&self, ui: &mut Ui, action: &mut Option<WsAction>) {
        let t = Theme::get(ui.ctx());
        if self.workspaces.list.is_empty() {
            ui.label(
                RichText::new("Save your tabs as a workspace to switch between sets of folders.")
                    .size(t.small())
                    .color(t.muted),
            );
            ui.separator();
        }
        for (i, w) in self.workspaces.list.iter().enumerate() {
            let cur = self.workspaces.is_current(&w.name);
            let sc = if i < SHORTCUTS {
                format!("Alt+Shift+{}", i + 1)
            } else {
                String::new()
            };
            let resp = ui.add(
                egui::Button::selectable(cur, w.name.as_str())
                    .shortcut_text(sc)
                    .min_size(Vec2::new(ui.available_width(), 0.0)),
            );
            let n = w.layout.tab_count();
            let resp = resp.on_hover_text(format!("{n} tab{}", if n == 1 { "" } else { "s" }));
            if resp.clicked() {
                *action = Some(WsAction::Open(w.name.clone()));
            }
        }
        if !self.workspaces.list.is_empty() {
            ui.separator();
        }
        if ui.button(theme::mi("Save tabs as workspace…")).clicked() {
            *action = Some(WsAction::SaveAs);
        }
        if let Some(c) = &self.workspaces.current {
            if ui.button(theme::mi("Rename workspace…")).clicked() {
                *action = Some(WsAction::Rename(c.clone()));
            }
            if ui.button(theme::mi("Delete workspace")).clicked() {
                *action = Some(WsAction::Delete(c.clone()));
            }
            let label = if self.workspaces.previous.is_some() {
                "Close workspace (back to previous tabs)"
            } else {
                "Close workspace"
            };
            if ui.button(theme::mi(label)).clicked() {
                *action = Some(WsAction::Close);
            }
        }
    }

    /// The sidebar's WORKSPACES section.
    pub(crate) fn workspaces_section(&self, ui: &mut Ui) -> Option<WsAction> {
        let mut action = None;
        for (i, w) in self.workspaces.list.iter().enumerate() {
            let cur = self.workspaces.is_current(&w.name);
            let n = w.layout.tab_count();
            let badge = n.to_string();
            let (resp, _) = crate::navtree::tree_row(
                ui,
                0,
                WORKSPACE,
                &w.name,
                cur,
                Some(&badge),
                crate::navtree::Expand::Leaf,
                false,
            );
            let mut tip = format!("{n} tab{}", if n == 1 { "" } else { "s" });
            if i < SHORTCUTS {
                tip.push_str(&format!("\nAlt+Shift+{}", i + 1));
            }
            if resp.clicked() {
                action = Some(WsAction::Open(w.name.clone()));
            }
            resp.on_hover_text(tip).context_menu(|ui| {
                if !cur && ui.button(theme::mi("Open workspace")).clicked() {
                    action = Some(WsAction::Open(w.name.clone()));
                }
                if cur && ui.button(theme::mi("Close workspace")).clicked() {
                    action = Some(WsAction::Close);
                }
                if ui.button(theme::mi("Rename workspace…")).clicked() {
                    action = Some(WsAction::Rename(w.name.clone()));
                }
                if ui.button(theme::mi("Delete workspace")).clicked() {
                    action = Some(WsAction::Delete(w.name.clone()));
                }
                ui.separator();
                if ui.button(theme::mi("Save tabs as workspace…")).clicked() {
                    action = Some(WsAction::SaveAs);
                }
            });
        }
        if self.workspaces.previous.is_some() && self.workspaces.current.is_some() {
            let (resp, _) = crate::navtree::tree_row(
                ui,
                0,
                glyph::HISTORY,
                "Previous tabs",
                false,
                None,
                crate::navtree::Expand::Leaf,
                false,
            );
            if resp
                .on_hover_text("The tabs you had open before switching to a workspace")
                .clicked()
            {
                action = Some(WsAction::Previous);
            }
        }
        action
    }
}

/// Segoe "Task View" glyph.
pub(crate) const WORKSPACE: char = '\u{E7C4}';

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(paths: &[&str]) -> Layout {
        Layout {
            sides: vec![WsSide {
                tabs: paths
                    .iter()
                    .map(|p| WsTab {
                        path: PathBuf::from(p),
                        view: None,
                    })
                    .collect(),
                active: 0,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn names_are_unique_and_rename_follows_current() {
        let mut w = Workspaces::default();
        assert!(w.add("Work", layout(&["C:\\a"])));
        assert!(!w.add("work", layout(&[])), "case-insensitive");
        w.current = Some("Work".into());
        assert!(w.add("Play", layout(&[])));
        assert!(!w.rename("Work", "PLAY"));
        assert!(w.rename("Work", "Office"));
        assert_eq!(w.current.as_deref(), Some("Office"));
        w.update_current(layout(&["C:\\b", "C:\\c"]));
        assert_eq!(w.get("office").unwrap().layout.tab_count(), 2);
        w.delete("Office");
        assert!(w.current.is_none());
        assert_eq!(w.list.len(), 1);
    }

    #[test]
    fn round_trips_json() {
        let mut w = Workspaces::default();
        w.add("Work", layout(&["C:\\a"]));
        w.previous = Some(layout(&["D:\\x"]));
        let back: Workspaces = serde_json::from_str(&w.to_json()).unwrap();
        assert_eq!(back, w);
    }
}
