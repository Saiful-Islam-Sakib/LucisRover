//! The left sidebar: bookmarks, quick access, recent folders, drives and WSL distros.

use crate::ui::widgets::ButtonRole;
use std::path::PathBuf;

use eframe::egui::{self, Align, Layout, Response, ScrollArea, Ui};
use lucis_rover_core::{format::format_size, path::display_path};

use crate::{
    app::App,
    commands::Cmd,
    navtree::{self, Expand},
    theme::{self, Theme, glyph, space},
    ui::{places::known_folder, repaint::wake},
    win::DriveKind,
};

const RECENT_SHOWN: usize = 8;
const FREQUENT_SHOWN: usize = 6;

enum PlaceAction {
    Open(PathBuf),
    NewTab(PathBuf),
    OtherSide(PathBuf),
    Eject(char),
    Storage,
    Pin(PathBuf),
    Unpin(usize),
    MoveFavorite(usize, isize),
    EditBookmark(PathBuf, egui::Rect),
    Ungroup(String),
    RenameGroup(String),
    ClearRecent,
    ForgetRecent(PathBuf),
    EmptyBin,
    DropHover(PathBuf),
    Forget(PathBuf),
    ClearFrequent,
    Rescan,
    RetryPlaces,
    Settings,
    Run(Cmd),
    EditPlace(usize),
    RemovePlace(usize),
    Toggle(navtree::ExpansionKey, PathBuf),
    Tag(crate::tags_ui::TagSide),
    Workspace(crate::workspaces::WsAction),
    Cloud(crate::cloud_ui::CloudAction),
    Basket(crate::basket::BasketAction),
    SearchFolder(crate::searchfolders::SfAction),
}

fn name_of(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| display_path(p))
}

fn drive_glyph(kind: DriveKind) -> char {
    match kind {
        DriveKind::Removable => glyph::USB,
        DriveKind::Network => glyph::NETWORK,
        DriveKind::Optical => glyph::DISC,
        _ => glyph::DRIVE,
    }
}

/// A row's own tooltip; on the rail, where the row shows no label, it leads with the name.
fn rail_tip(rail: bool, name: &str, tip: &str) -> String {
    if rail {
        format!("{name} — {tip}")
    } else {
        tip.to_owned()
    }
}

/// What a sidebar row looks like.
struct Row<'a> {
    depth: usize,
    g: char,
    label: &'a str,
    selected: bool,
    badge: Option<&'a str>,
    expand: Expand,
    /// Tree key toggled by the chevron.
    key: Option<navtree::ExpansionKey>,
    folder: bool,
}

impl<'a> Row<'a> {
    fn new(depth: usize, g: char, label: &'a str, selected: bool) -> Self {
        Self {
            depth,
            g,
            label,
            selected,
            badge: None,
            expand: Expand::Leaf,
            key: None,
            folder: false,
        }
    }

    fn badge(mut self, badge: Option<&'a str>) -> Self {
        self.badge = badge;
        self
    }

    fn expand(mut self, key: navtree::ExpansionKey, expand: Expand) -> Self {
        self.key = Some(key);
        self.expand = expand;
        self
    }

    fn folder(mut self) -> Self {
        self.folder = true;
        self
    }
}

/// Shared click handling: click opens, middle-click opens a new tab, right-click shows a menu,
/// the chevron expands.
fn place_item(
    ui: &mut Ui,
    row: Row<'_>,
    path: &std::path::Path,
    action: &mut Option<PlaceAction>,
    extra_menu: impl FnOnce(&mut Ui, &mut Option<PlaceAction>),
) -> Response {
    let (resp, toggled) = navtree::tree_row(
        ui,
        row.depth,
        row.g,
        row.label,
        row.selected,
        row.badge,
        row.expand,
        row.folder,
    );
    if (egui::DragAndDrop::has_payload_of_type::<crate::dragdrop::Payload>(ui.ctx())
        || ui.ctx().input(|i| !i.raw.hovered_files.is_empty()))
        && lucis_rover_core::provider::is_filesystem(path)
    {
        let mut hover = None;
        crate::dragdrop::target(ui, resp.rect, path, &mut hover);
        if let Some(p) = hover {
            *action = Some(PlaceAction::DropHover(p));
        }
    }
    if toggled && let Some(k) = &row.key {
        *action = Some(PlaceAction::Toggle(k.clone(), path.to_path_buf()));
    } else if resp.middle_clicked() {
        *action = Some(PlaceAction::NewTab(path.to_path_buf()));
    } else if resp.double_clicked()
        && row.expand != Expand::Leaf
        && let Some(k) = &row.key
    {
        *action = Some(PlaceAction::Toggle(k.clone(), path.to_path_buf()));
    } else if resp.clicked() {
        *action = Some(PlaceAction::Open(path.to_path_buf()));
    }
    resp.context_menu(|ui| {
        if ui.button(theme::mi("Open in new tab")).clicked() {
            *action = Some(PlaceAction::NewTab(path.to_path_buf()));
        }
        if ui.button(theme::mi("Open in other pane")).clicked() {
            *action = Some(PlaceAction::OtherSide(path.to_path_buf()));
        }
        if let Some(k) = &row.key
            && row.expand != Expand::Leaf
            && !crate::ui::widgets::rail(ui.ctx())
        {
            let label = if row.expand == Expand::Open {
                "Collapse"
            } else {
                "Expand"
            };
            if ui.button(theme::mi(label)).clicked() {
                *action = Some(PlaceAction::Toggle(k.clone(), path.to_path_buf()));
            }
        }
        extra_menu(ui, action);
    });
    resp
}

/// Sections whose rows expand into real folders.
const SEC_FAV: &str = "fav";
const SEC_QUICK: &str = "quick";
const SEC_PC: &str = "pc";
const SEC_NET: &str = "net";
const SEC_WSL: &str = "wsl";
impl App {
    /// One bookmark group: its subgroups (collapsible) and then its bookmarks.
    fn bookmark_group(
        &self,
        ui: &mut Ui,
        folder: &str,
        depth: usize,
        current: Option<&PathBuf>,
        action: &mut Option<PlaceAction>,
    ) {
        for sub in self.features.bookmarks.subfolders(folder) {
            let id = ui.make_persistent_id(("bm-group", &sub));
            let open = ui.data_mut(|d| d.get_persisted::<bool>(id)).unwrap_or(true);
            let label = sub.rsplit('/').next().unwrap_or(&sub).to_owned();
            let expand = if open { Expand::Open } else { Expand::Closed };
            let (resp, toggled) = navtree::tree_row(
                ui,
                depth,
                glyph::LIBRARY,
                &label,
                false,
                None,
                expand,
                false,
            );
            if toggled || resp.clicked() {
                ui.data_mut(|d| d.insert_persisted(id, !open));
            }
            resp.context_menu(|ui| {
                if ui.button(theme::mi("Rename group…")).clicked() {
                    *action = Some(PlaceAction::RenameGroup(sub.clone()));
                }
                if ui.button(theme::mi("Ungroup")).clicked() {
                    *action = Some(PlaceAction::Ungroup(sub.clone()));
                }
            });
            if open {
                self.bookmark_group(ui, &sub, depth + 1, current, action);
            }
        }
        let items = self.features.bookmarks.in_folder(folder);
        let n = items.len();
        for (k, i) in items.into_iter().enumerate() {
            let b = &self.features.bookmarks.items[i];
            let p = &b.path;
            let is_dir = !p.is_file();
            let badge = b.shortcut.map(|n| n.to_string());
            let mut row = Row::new(
                depth,
                if is_dir {
                    glyph::FOLDER_FILL
                } else {
                    glyph::DOCUMENT
                },
                &b.name,
                current == Some(p),
            )
            .badge(badge.as_deref());
            if is_dir {
                let key = navtree::key(SEC_FAV, p);
                let exp = self.services.tree.folder_state(&key, p);
                row = row.expand(key, exp).folder();
            }
            let expanded = row.expand == Expand::Open;
            let resp = place_item(ui, row, p, action, |ui, a| {
                ui.separator();
                if ui.button(theme::mi("Edit bookmark…")).clicked() {
                    *a = Some(PlaceAction::EditBookmark(p.clone(), egui::Rect::NOTHING));
                }
                if ui
                    .add_enabled(k > 0, egui::Button::new(theme::mi("Move up")))
                    .clicked()
                {
                    *a = Some(PlaceAction::MoveFavorite(i, -1));
                }
                if ui
                    .add_enabled(k + 1 < n, egui::Button::new(theme::mi("Move down")))
                    .clicked()
                {
                    *a = Some(PlaceAction::MoveFavorite(i, 1));
                }
                if ui.button(theme::mi("Remove bookmark")).clicked() {
                    *a = Some(PlaceAction::Unpin(i));
                }
            });
            if let Some(tag) = b.color
                && !crate::ui::widgets::rail(ui.ctx())
            {
                let right = if b.shortcut.is_some() { 26.0 } else { 12.0 };
                ui.painter().circle_filled(
                    egui::pos2(resp.rect.right() - right, resp.rect.center().y),
                    3.5,
                    crate::bookmark_ui::tag_color(tag),
                );
            }
            let mut tip = display_path(p);
            if let Some(n) = b.shortcut {
                tip.push_str(&format!("\nCtrl+Alt+{n}"));
            }
            if !b.note.is_empty() {
                tip.push_str(&format!("\n\n{}", b.note));
            }
            let resp = resp.on_hover_text(tip);
            // The menu can't know the row's rect; anchor the editor to it here.
            if let Some(PlaceAction::EditBookmark(_, at)) = action
                && !at.is_positive()
            {
                *at = resp.rect;
            }
            if expanded {
                self.folder_children(ui, SEC_FAV, p, depth + 1, current, action);
            }
        }
    }

    pub(crate) fn load_places(&mut self) {
        if let Err(error) = self.services.places.refresh(&wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn poll_places(&mut self) {
        let errors = self.services.places.poll();
        if !errors.is_empty() {
            self.notify(errors.join("\n"));
        }
    }

    pub(crate) fn sidebar(&mut self, ui: &mut Ui) {
        let t = Theme::get(ui.ctx());
        let current = self.location(self.navigation.active);
        self.services.tree.reveal(current.as_deref());
        let is_cur = |p: &PathBuf| current.as_ref() == Some(p);
        let mut action = None;
        let full = ui.max_rect();
        let rail = self.preferences.settings.sidebar_collapsed;
        crate::ui::widgets::set_rail(ui.ctx(), rail);
        // The collapse toggle: top right when expanded, centred on the rail.
        const TOGGLE: f32 = 26.0;
        let toggle_at = if rail {
            egui::pos2(full.center().x, full.top() + TOGGLE / 2.0)
        } else {
            egui::pos2(full.right() - TOGGLE / 2.0, full.top() + TOGGLE / 2.0)
        };
        let (g, tip) = if rail {
            (glyph::CHEVRON_RIGHT, "Expand the sidebar (Ctrl+Shift+B)")
        } else {
            (glyph::CHEVRON_LEFT, "Collapse the sidebar (Ctrl+Shift+B)")
        };
        if ui
            .put(
                egui::Rect::from_center_size(toggle_at, egui::Vec2::splat(TOGGLE)),
                |ui: &mut Ui| theme::icon_button_sized(ui, g, true, TOGGLE, 12.0),
            )
            .on_hover_text(tip)
            .button_role(tip)
            .clicked()
        {
            action = Some(PlaceAction::Run(Cmd::ToggleSidebar));
        }
        let footer_h = t.side_row + 12.0;
        // The list starts below the toggle, with a divider once rows scroll under it (as the
        // footer has), so a half-scrolled row never looks like it sits beneath the button.
        let list_top = full.top() + TOGGLE + 4.0;
        let list = egui::Rect::from_x_y_ranges(full.x_range(), list_top..=full.bottom() - footer_h);
        let mut lui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(list)
                .layout(Layout::top_down(Align::Min))
                .accessibility_role(egui::accesskit::Role::Tree)
                .accessibility_label("Navigation"),
        );
        let scrolled = ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut lui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                if let Some(a) = self.basket_section(ui) {
                    action = Some(PlaceAction::Basket(a));
                }
                if self.preferences.settings.side_workspaces
                    && !self.features.workspaces.list.is_empty()
                    && theme::side_heading(ui, "WORKSPACES")
                    && let Some(a) = self.workspaces_section(ui)
                {
                    action = Some(PlaceAction::Workspace(a));
                }
                if self.preferences.settings.side_bookmarks
                    && !(rail && self.features.bookmarks.items.is_empty())
                    && theme::side_heading(ui, "BOOKMARKS")
                {
                    if self.features.bookmarks.items.is_empty() && !rail {
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.add_space(12.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(
                                        "Click the star in the address bar or press Ctrl+D to bookmark a folder or file.",
                                    )
                                    .size(t.small())
                                    .color(t.faint),
                                )
                                .wrap(),
                            );
                        });
                    }
                    self.bookmark_group(ui, "", 0, current.as_ref(), &mut action);
                }
                if !self.features.search_folders.list.is_empty()
                    && theme::side_heading(ui, "SEARCHES")
                    && let Some(a) = self.search_folders_section(ui)
                {
                    action = Some(PlaceAction::SearchFolder(a));
                }
                if let Some(error) = self.services.places.error() {
                    let retry = if rail {
                        navtree::tree_row(ui, 0, glyph::WARNING, error, false, None, Expand::Leaf, false)
                            .0
                            .clicked()
                    } else {
                        crate::ui::places::error(ui, error)
                    };
                    if retry {
                        action = Some(PlaceAction::RetryPlaces);
                    }
                }
                let Some(places) = self.services.places.snapshot() else {
                    if self.services.places.error().is_some() {
                        return;
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        crate::ui::widgets::busy_ring(ui, 12.0);
                        if !rail {
                            ui.label(
                                egui::RichText::new("Loading locations…")
                                    .size(t.small())
                                    .color(t.muted),
                            );
                        }
                    });
                    return;
                };
                if self.preferences.settings.side_quick && theme::side_heading(ui, "QUICK ACCESS") {
                    for (kind, p) in &places.quick {
                        let (label, g) = known_folder(*kind);
                        let key = navtree::key(SEC_QUICK, p);
                        let exp = self.services.tree.folder_state(&key, p);
                        place_item(
                            ui,
                            Row::new(0, g, label, is_cur(p)).expand(key, exp),
                            p,
                            &mut action,
                            |ui, a| {
                                if ui.button(theme::mi("Add bookmark")).clicked() {
                                    *a = Some(PlaceAction::Pin(p.clone()));
                                }
                            },
                        )
                        .on_hover_text(display_path(p));
                        if exp == Expand::Open {
                            self.folder_children(
                                ui,
                                SEC_QUICK,
                                p,
                                1,
                                current.as_ref(),
                                &mut action,
                            );
                        }
                    }
                }

                let frequent: Vec<PathBuf> = if self.preferences.settings.frequent_folders {
                    crate::session::frequent(&self.navigation.visits, crate::session::now_secs())
                        .into_iter()
                        .filter(|p| {
                            !self.features.bookmarks.contains(Some(p))
                                && !places.quick.iter().any(|(_, q)| q == p)
                        })
                        .take(FREQUENT_SHOWN)
                        .map(PathBuf::from)
                        .collect()
                } else {
                    Vec::new()
                };
                if !frequent.is_empty() && theme::side_heading(ui, "FREQUENT") {
                    for p in &frequent {
                        let name = name_of(p);
                        place_item(
                            ui,
                            Row::new(0, glyph::FOLDER, &name, is_cur(p)),
                            p,
                            &mut action,
                            |ui, a| {
                                if ui.button(theme::mi("Add bookmark")).clicked() {
                                    *a = Some(PlaceAction::Pin(p.clone()));
                                }
                                if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::UNPIN, "Remove from Frequent")).clicked() {
                                    *a = Some(PlaceAction::Forget(p.clone()));
                                }
                                if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::CLEAR, "Clear frequent folders")).clicked() {
                                    *a = Some(PlaceAction::ClearFrequent);
                                }
                            },
                        )
                        .on_hover_text(display_path(p));
                    }
                }

                let recent_open = self.preferences.settings.side_recent
                    && !self.navigation.recent.is_empty()
                    && {
                        let (open, clear) = crate::ui::widgets::side_heading_with(
                            ui,
                            "RECENT",
                            Some((glyph::CLEAR, "Clear recent folders")),
                        );
                        if clear {
                            action = Some(PlaceAction::ClearRecent);
                        }
                        open
                    };
                if recent_open {
                    for p in self.navigation.recent.iter().take(RECENT_SHOWN) {
                        let name = name_of(p);
                        place_item(
                            ui,
                            Row::new(0, glyph::HISTORY, &name, is_cur(p)),
                            p,
                            &mut action,
                            |ui, a| {
                                if ui.button(theme::mi("Add bookmark")).clicked() {
                                    *a = Some(PlaceAction::Pin(p.clone()));
                                }
                                if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::UNPIN, "Remove from Recent")).clicked() {
                                    *a = Some(PlaceAction::ForgetRecent(p.clone()));
                                }
                                if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::CLEAR, "Clear recent folders")).clicked() {
                                    *a = Some(PlaceAction::ClearRecent);
                                }
                            },
                        )
                        .on_hover_text(display_path(p));
                    }
                }

                if self.preferences.settings.side_tags
                    && theme::side_heading(ui, "TAGS")
                    && let Some(a) = self.tags_section(ui)
                {
                    action = Some(PlaceAction::Tag(a));
                }

                if self.preferences.settings.side_cloud
                    && theme::side_heading(ui, "CLOUD")
                    && let Some(a) = self.cloud_section(ui, current.as_ref())
                {
                    action = Some(PlaceAction::Cloud(a));
                }

                if theme::side_heading(ui, "LOCATIONS") {
                    // This PC › drives › folders
                    let pc = lucis_rover_core::path::this_pc();
                    let pc_key = navtree::key(SEC_PC, &pc);
                    let pc_exp = if self.services.tree.is_open(&pc_key) {
                        Expand::Open
                    } else {
                        Expand::Closed
                    };
                    place_item(
                        ui,
                        Row::new(0, glyph::PC, "This PC", is_cur(&pc)).expand(pc_key, pc_exp),
                        &pc,
                        &mut action,
                        |ui, a| {
                            if ui.button(theme::mi("Storage and drives…")).clicked() {
                                *a = Some(PlaceAction::Storage);
                            }
                            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::REFRESH, "Rescan drives")).clicked() {
                                *a = Some(PlaceAction::Rescan);
                            }
                        },
                    )
                    .on_hover_text(rail_tip(rail, "This PC", "Folders, drives and network locations"));
                    if pc_exp == Expand::Open {
                        for d in &places.drives {
                            let look = self.drive_look(d.letter, d.kind);
                            let mut tip = if let Some(network) = &look.network {
                                format!("Network drive → {network}")
                            } else if let Some(alias) = &look.alias_of {
                                format!("Folder alias → {alias} (shares the target's capacity)")
                            } else if d.filesystem.is_empty() {
                                "Not ready or unrecognized filesystem".to_owned()
                            } else {
                                d.filesystem.clone()
                            };
                            let space = d.space.filter(|s| {
                                s.1 > 0 && look.alias_of.is_none() && look.network.is_none()
                            });
                            if let Some((free, total)) = space {
                                tip.push_str(&format!(
                                    "\n{} free of {}",
                                    format_size(free),
                                    format_size(total)
                                ));
                            }
                            let title = if self.preferences.settings.drive_letter_first {
                                d.title_letter_first()
                            } else {
                                d.title()
                            };
                            let badge = if look.ejecting {
                                Some("Ejecting…".to_owned())
                            } else {
                                space.map(|(free, _)| format!("{} free", format_size(free)))
                            };
                            let key = navtree::key(SEC_PC, &d.root);
                            let exp = self.services.tree.folder_state(&key, &d.root);
                            place_item(
                                ui,
                                Row::new(1, drive_glyph(d.kind), &title, is_cur(&d.root))
                                    .badge(badge.as_deref())
                                    .expand(key, exp),
                                &d.root,
                                &mut action,
                                |ui, a| {
                                    if look.ejectable && ui.button(theme::mi("Eject")).clicked() {
                                        *a = Some(PlaceAction::Eject(d.letter));
                                    }
                                    if look.network.is_some() && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::DISCONNECT, "Disconnect…")).clicked()
                                    {
                                        *a = Some(PlaceAction::Run(Cmd::DisconnectNetworkDrive));
                                    }
                                    if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::STORAGE, "Storage and drives…")).clicked() {
                                        *a = Some(PlaceAction::Storage);
                                    }
                                    if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::REFRESH, "Rescan drives")).clicked() {
                                        *a = Some(PlaceAction::Rescan);
                                    }
                                },
                            )
                            .on_hover_text(tip);
                            if let Some((free, total)) = space
                                && !rail
                            {
                                theme::capacity_bar(
                                    ui,
                                    1.0 - free as f32 / total as f32,
                                    navtree::label_indent(1),
                                );
                            }
                            if exp == Expand::Open {
                                self.folder_children(
                                    ui,
                                    SEC_PC,
                                    &d.root,
                                    2,
                                    current.as_ref(),
                                    &mut action,
                                );
                            }
                        }
                    }

                    let bin = lucis_rover_core::path::recycle_bin();
                    place_item(
                        ui,
                        Row::new(0, glyph::DELETE, "Recycle Bin", is_cur(&bin)),
                        &bin,
                        &mut action,
                        |ui, a| {
                            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::CLEAR, "Empty Recycle Bin…")).clicked() {
                                *a = Some(PlaceAction::EmptyBin);
                            }
                        },
                    )
                    .on_hover_text(rail_tip(rail, "Recycle Bin", "Deleted items on every drive"));

                    // Network › computers + saved locations
                    let net = lucis_rover_core::path::network();
                    let net_key = navtree::key(SEC_NET, &net);
                    let net_exp = if self.services.tree.is_open(&net_key) {
                        Expand::Open
                    } else {
                        Expand::Closed
                    };
                    place_item(
                        ui,
                        Row::new(0, glyph::NETWORK, "Network", is_cur(&net))
                            .expand(net_key, net_exp),
                        &net,
                        &mut action,
                        |ui, a| {
                            if ui.button(theme::mi("Map network drive…")).clicked() {
                                *a = Some(PlaceAction::Run(Cmd::MapNetworkDrive));
                            }
                            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::DISCONNECT, "Disconnect network drive…")).clicked() {
                                *a = Some(PlaceAction::Run(Cmd::DisconnectNetworkDrive));
                            }
                            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::ADD, "Add network location…")).clicked() {
                                *a = Some(PlaceAction::Run(Cmd::AddNetworkLocation));
                            }
                        },
                    )
                    .on_hover_text(rail_tip(
                        rail,
                        "Network",
                        "Computers on your network, mapped drives and saved locations",
                    ));
                    if net_exp == Expand::Open {
                        for c in self.features.network.computers.iter().flatten() {
                            place_item(
                                ui,
                                Row::new(1, glyph::SERVER, &c.name, is_cur(&c.path)),
                                &c.path,
                                &mut action,
                                |_, _| {},
                            );
                        }
                        for (i, place) in self.features.network_places.iter().enumerate() {
                            let Some(p) = crate::network_ui::place_path(place) else {
                                continue;
                            };
                            let browsable = !lucis_rover_core::path::is_ftp(&p);
                            let key = navtree::key(SEC_NET, &p);
                            let exp = if browsable {
                                self.services.tree.folder_state(&key, &p)
                            } else {
                                Expand::Leaf
                            };
                            place_item(
                                ui,
                                Row::new(
                                    1,
                                    crate::network_ui::place_glyph(place),
                                    &place.name,
                                    is_cur(&p),
                                )
                                .expand(key, exp),
                                &p,
                                &mut action,
                                |ui, a| {
                                    if ui.button(theme::mi("Edit…")).clicked() {
                                        *a = Some(PlaceAction::EditPlace(i));
                                    }
                                    if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::REMOVE, "Remove")).clicked() {
                                        *a = Some(PlaceAction::RemovePlace(i));
                                    }
                                },
                            )
                            .on_hover_text(display_path(&place.address));
                            if exp == Expand::Open {
                                self.folder_children(
                                    ui,
                                    SEC_NET,
                                    &p,
                                    2,
                                    current.as_ref(),
                                    &mut action,
                                );
                            }
                        }
                    }

                    // Linux (WSL) › distros › folders
                    if self.preferences.settings.side_linux && !places.wsl.is_empty() {
                        let wsl = PathBuf::from(r"\\wsl.localhost");
                        let wsl_key = navtree::key(SEC_WSL, &wsl);
                        let open = self.services.tree.is_open(&wsl_key);
                        let (resp, toggled) = navtree::tree_row(
                            ui,
                            0,
                            glyph::LINUX,
                            "Linux",
                            false,
                            None,
                            if open { Expand::Open } else { Expand::Closed },
                            false,
                        );
                        if toggled || resp.clicked() {
                            action = Some(PlaceAction::Toggle(wsl_key, wsl.clone()));
                        }
                        resp.on_hover_text(rail_tip(rail, "Linux", "Linux distributions (WSL)"));
                        if open {
                            for p in &places.wsl {
                                let key = navtree::key(SEC_WSL, p);
                                let exp = self.services.tree.folder_state(&key, p);
                                let name = crate::ui::places::wsl_caption(p);
                                place_item(
                                    ui,
                                    Row::new(1, glyph::LINUX, &name, is_cur(p)).expand(key, exp),
                                    p,
                                    &mut action,
                                    |_, _| {},
                                );
                                if exp == Expand::Open {
                                    self.folder_children(
                                        ui,
                                        SEC_WSL,
                                        p,
                                        2,
                                        current.as_ref(),
                                        &mut action,
                                    );
                                }
                            }
                        }
                    }
                }
                ui.add_space(8.0);
            })
            .state
            .clamped_offset()
            .y
            > 0.0;
        if scrolled {
            ui.painter().hline(
                full.x_range(),
                list_top - 2.0,
                egui::Stroke::new(1.0, t.line),
            );
        }

        let footer = egui::Rect::from_x_y_ranges(
            full.x_range(),
            full.bottom() - footer_h + 8.0..=full.bottom(),
        );
        ui.painter().hline(
            full.x_range(),
            footer.top() - 4.0,
            egui::Stroke::new(1.0, t.line),
        );
        let mut fui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(footer)
                .layout(Layout::top_down(Align::Min)),
        );
        if theme::side_item(
            &mut fui,
            glyph::SETTINGS,
            "Settings",
            self.presentation.settings_open,
            None,
        )
        .on_hover_text("Settings (Ctrl+,)")
        .button_role("Settings")
        .clicked()
        {
            action = Some(PlaceAction::Settings);
        }
        ui.allocate_rect(full, egui::Sense::hover());
        crate::ui::widgets::set_rail(ui.ctx(), false);
        for p in self.services.tree.take_wanted() {
            self.load_tree_children(p);
        }

        let s = self.navigation.active;
        match action {
            Some(PlaceAction::Tag(a)) => self.apply_tag_side(a),
            Some(PlaceAction::Workspace(a)) => self.ws_action(a),
            Some(PlaceAction::Cloud(a)) => self.cloud_action(a),
            Some(PlaceAction::Basket(a)) => self.basket_action(a),
            Some(PlaceAction::SearchFolder(a)) => self.search_folder_action(a),
            Some(PlaceAction::Open(p)) if p.is_file() => self.open_files(vec![p]),
            Some(PlaceAction::Open(p)) => self.navigate(s, p),
            Some(PlaceAction::NewTab(p)) => self.open_tab(s, p, true),
            Some(PlaceAction::OtherSide(p)) => {
                self.navigation.split = true;
                self.navigate(1 - s, p);
            }
            Some(PlaceAction::Eject(letter)) => self.eject_drive(letter),
            Some(PlaceAction::Storage) => self.open_storage(),
            Some(PlaceAction::Pin(p)) => {
                self.features.bookmarks.add(p);
            }
            Some(PlaceAction::Unpin(i)) => {
                self.features.bookmarks.remove(i);
            }
            Some(PlaceAction::MoveFavorite(i, d)) => self.features.bookmarks.shift(i, d),
            Some(PlaceAction::EditBookmark(p, at)) => self.edit_bookmark(p, at),
            Some(PlaceAction::Ungroup(f)) => self.features.bookmarks.rename_folder(&f, ""),
            Some(PlaceAction::RenameGroup(from)) => {
                let text = from.rsplit('/').next().unwrap_or(&from).to_owned();
                self.presentation.group_rename = Some(GroupRename {
                    from,
                    text,
                    error: None,
                    focus: true,
                });
            }
            Some(PlaceAction::ClearRecent) => self.navigation.recent.clear(),
            Some(PlaceAction::ForgetRecent(p)) => self.navigation.recent.retain(|r| *r != p),
            Some(PlaceAction::EmptyBin) => {
                // Confirmed on the page, which lists what will go.
                self.navigate(s, lucis_rover_core::path::recycle_bin());
                self.features.recycle_bin.confirm =
                    Some(crate::features::recycle_bin::state::Confirm::Empty);
            }
            Some(PlaceAction::DropHover(p)) => self.navigation.drop_hover = Some(p),
            Some(PlaceAction::Forget(p)) => self.navigation.visits.retain(|v| v.path != p),
            Some(PlaceAction::ClearFrequent) => self.navigation.visits.clear(),
            Some(PlaceAction::Rescan) => {
                self.services.places.clear();
                self.load_places();
            }
            Some(PlaceAction::RetryPlaces) => self.load_places(),
            Some(PlaceAction::Settings) => self.run(Cmd::OpenSettings),
            Some(PlaceAction::Run(c)) => self.run(c),
            Some(PlaceAction::EditPlace(i)) => self.open_place_dialog(Some(i)),
            Some(PlaceAction::RemovePlace(i)) => self.remove_place(i),
            Some(PlaceAction::Toggle(key, p)) => {
                let folder = !lucis_rover_core::path::is_page(&p)
                    && p != std::path::Path::new(r"\\wsl.localhost");
                if lucis_rover_core::path::is_network(&p)
                    && self.features.network.computers.is_none()
                    && !self.services.tree.is_open(&key)
                {
                    self.scan_network();
                }
                self.toggle_tree(key, folder.then_some(p));
            }
            None => {}
        }
    }
}

impl App {
    /// Subfolder rows under an expanded folder, recursively.
    fn folder_children(
        &self,
        ui: &mut Ui,
        sec: &str,
        parent: &std::path::Path,
        depth: usize,
        current: Option<&PathBuf>,
        action: &mut Option<PlaceAction>,
    ) {
        // The collapsed sidebar shows top-level entries only, never folder trees.
        if crate::ui::widgets::rail(ui.ctx()) {
            return;
        }
        if let Some(error) = self.services.tree.error(parent) {
            ui.horizontal(|ui| {
                ui.add_space(navtree::label_indent(depth));
                if crate::ui::widgets::inline_error(ui, "Subfolders are unavailable", error) {
                    self.services.tree.request(parent);
                }
            });
        }
        let Some(children) = self.services.tree.children(parent) else {
            if self.services.tree.loading(parent) {
                let t = Theme::get(ui.ctx());
                ui.horizontal(|ui| {
                    ui.add_space(navtree::label_indent(depth));
                    ui.label(
                        egui::RichText::new("Loading…")
                            .size(t.small())
                            .color(t.faint),
                    );
                });
            } else if self.services.tree.error(parent).is_none() {
                self.services.tree.request(parent);
            }
            return;
        };
        for p in children {
            let key = navtree::key(sec, p);
            let exp = self.services.tree.folder_state(&key, p);
            let name = name_of(p);
            let selected = current == Some(p);
            let resp = place_item(
                ui,
                Row::new(depth, glyph::FOLDER_FILL, &name, selected)
                    .expand(key, exp)
                    .folder(),
                p,
                action,
                |ui, a| {
                    if ui.button(theme::mi("Add bookmark")).clicked() {
                        *a = Some(PlaceAction::Pin(p.clone()));
                    }
                },
            );
            if selected && sec == SEC_PC && self.services.tree.scroll_pending.take() {
                resp.scroll_to_me(Some(Align::Center));
            }
            if exp == Expand::Open {
                self.folder_children(ui, sec, p, depth + 1, current, action);
            }
        }
    }
}

/// "Rename group…" on a bookmark group.
pub(crate) struct GroupRename {
    from: String,
    text: String,
    error: Option<String>,
    focus: bool,
}

impl App {
    pub(crate) fn group_rename_dialog(&mut self, ctx: &egui::Context) {
        let Some(r) = &mut self.presentation.group_rename else {
            return;
        };
        let t = Theme::get(ctx);
        let mut ok = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let mut close = false;
        let modal =
            crate::ui::widgets::modal(ctx, egui::Id::unique("group-rename")).show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading("Rename group");
                ui.add_space(space::L);
                ui.label(egui::RichText::new("Name").color(t.muted));
                let edit =
                    ui.add(egui::TextEdit::singleline(&mut r.text).desired_width(f32::INFINITY));
                if std::mem::take(&mut r.focus) {
                    edit.request_focus();
                }
                if let Some(e) = &r.error {
                    ui.add_space(space::M);
                    crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, e);
                }
                crate::ui::widgets::dialog_buttons(ui, |ui| {
                    if crate::ui::widgets::ghost_button(ui, &t, Some(glyph::CLOSE), "Cancel", false)
                        .clicked()
                    {
                        close = true;
                    }
                    if crate::ui::widgets::primary_button(ui, &t, glyph::RENAME, "Rename").clicked()
                    {
                        ok = true;
                    }
                });
            });
        if ok {
            match self.features.bookmarks.rename_group(&r.from, &r.text) {
                Ok(()) => close = true,
                Err(e) => r.error = Some(e),
            }
        }
        if close || modal.should_close() {
            self.presentation.group_rename = None;
        }
    }
}
