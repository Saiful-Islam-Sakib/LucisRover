//! List outcomes and item/background/sort/group/view menus.

use crate::{
    commands::{Cmd, Source, info, shortcut_text},
    ops_ui::RenameResult,
    settings::ViewMode,
    theme::{self, glyph},
};
use egui::{Id, Rect, Sense, Ui};
use lucis_rover_core::{
    entry::Entry,
    group::GroupBy,
    sort::{SortKey, SortSpec},
};

pub(crate) enum RowAction {
    Click { pos: usize, ctrl: bool, shift: bool },
    Toggle(usize),
    Activate(usize),
    Secondary(usize),
    NewTab(usize),
    SelectRange(usize, usize),
    ClearSelection,
}

/// What the background (empty space) menu asked for.
pub(super) enum BgAction {
    Cmd(Cmd),
    Sort(SortSpec),
    Group(GroupBy),
    View(ViewMode),
}

#[derive(Default)]
pub(super) struct Outcome {
    pub(super) rename: Option<RenameResult>,
    pub(super) non_ascii: String,
    pub(super) sort: Option<SortSpec>,
    pub(super) action: Option<RowAction>,
    pub(super) menu: Option<Option<Cmd>>,
    pub(super) background: Option<BgAction>,
    pub(super) columns: Option<Vec<crate::settings::ColumnWidth>>,
    pub(super) tip: Option<std::path::PathBuf>,
    pub(super) cursor_rect: Option<Rect>,
    pub(super) drag_start: Option<usize>,
    pub(super) drop: Option<std::path::PathBuf>,
    pub(super) tag: Option<crate::tags_ui::TagMenu>,
    pub(super) plugin: Option<(crate::plugins_ui::ActionRef, lucis_rover_plugins::Place)>,
    pub(super) plugin_column: Option<String>,
    /// A problem to show as a notice.
    pub(super) notice: Option<String>,
}

/// The right-click menu for items; `menu` receives `Some(cmd)` or `None` for "Open".
/// Laid out like Windows 11: an icon row for clipboard actions, common verbs, then the rest in
/// "More" so the menu fits on small windows.
pub(super) fn item_menu(
    ui: &mut Ui,
    e: &Entry,
    env: &super::context::ListEnv<'_>,
    out: &mut Outcome,
) {
    let menu = &mut out.menu;
    let tag = &mut out.tag;
    let plugin = &mut out.plugin;
    let tags = env.tags;
    let diff_pick = env.diff_pick;
    let ctx = ui.ctx().clone();
    let item = |ui: &mut Ui, label: &str, cmd: Option<Cmd>| {
        let sc = cmd.map(|c| shortcut_text(&ctx, c)).unwrap_or_default();
        ui.add_enabled(
            cmd.is_none_or(|cmd| info(cmd).enabled(Source::Menu)),
            egui::Button::new(theme::mi(label)).shortcut_text(sc),
        )
        .clicked()
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for (g, label, cmd) in [
            (glyph::CUT, "Cut", Cmd::CutItems),
            (glyph::COPY, "Copy", Cmd::CopyItems),
            (glyph::PASTE, "Paste", Cmd::Paste),
            (glyph::RENAME, "Rename", Cmd::Rename),
            (glyph::DELETE, "Delete", Cmd::Trash),
        ] {
            let sc = shortcut_text(ui.ctx(), cmd);
            let tip = if sc.is_empty() {
                label.to_owned()
            } else {
                format!("{label} ({sc})")
            };
            if theme::icon_button(ui, g, info(cmd).enabled(Source::Menu))
                .on_hover_text(tip)
                .clicked()
            {
                *menu = Some(Some(cmd));
                ui.close();
            }
        }
    });
    ui.separator();
    if item(ui, "Open", None) {
        *menu = Some(None);
    }
    if e.is_dir {
        if item(ui, "Open in new tab", Some(Cmd::OpenInNewTab)) {
            *menu = Some(Some(Cmd::OpenInNewTab));
        }
        if item(ui, "Open in other pane", None) {
            *menu = Some(Some(Cmd::ShowInOtherSide));
        }
        if item(ui, "Disk usage…", Some(Cmd::DiskUsage)) {
            *menu = Some(Some(Cmd::DiskUsage));
        }
    } else {
        if item(ui, "Open with…", Some(Cmd::OpenWith)) {
            *menu = Some(Some(Cmd::OpenWith));
        }
        let compare = match diff_pick {
            Some(p) if p != e.path => format!(
                "Compare with \u{201C}{}\u{201D}",
                p.file_name().unwrap_or_default().to_string_lossy()
            ),
            _ => "Compare files".to_owned(),
        };
        if item(ui, &compare, Some(Cmd::CompareFiles)) {
            *menu = Some(Some(Cmd::CompareFiles));
        }
        if item(ui, "Checksums…", Some(Cmd::Checksums)) {
            *menu = Some(Some(Cmd::Checksums));
        }
        if crate::archive::is_supported(&e.path)
            && item(ui, "Browse archive", Some(Cmd::BrowseArchive))
        {
            *menu = Some(Some(Cmd::BrowseArchive));
        }
        if crate::archive::is_supported(&e.path)
            && item(ui, "Browse archive in tab", Some(Cmd::BrowseArchiveTab))
        {
            *menu = Some(Some(Cmd::BrowseArchiveTab));
        }
        if crate::archive::is_supported(&e.path) && item(ui, "Extract all", Some(Cmd::ExtractAll)) {
            *menu = Some(Some(Cmd::ExtractAll));
        }
    }
    if item(ui, "Compress to ZIP file", Some(Cmd::CompressZip)) {
        *menu = Some(Some(Cmd::CompressZip));
    }
    if item(ui, "Compress to…", Some(Cmd::CompressAs)) {
        *menu = Some(Some(Cmd::CompressAs));
    }
    if item(ui, "Add to basket", Some(Cmd::AddToBasket)) {
        *menu = Some(Some(Cmd::AddToBasket));
    }
    if item(ui, "Bookmark", Some(Cmd::ToggleFavorite)) {
        *menu = Some(Some(Cmd::ToggleFavorite));
    }
    ui.menu_button(theme::mi("Tags"), |ui| {
        crate::tags_ui::tags_menu(ui, tags, &e.path, tag);
    });
    if !e.is_dir
        && crate::win::is_mountable_image(&e.path)
        && item(ui, "Mount image", Some(Cmd::MountImage))
    {
        *menu = Some(Some(Cmd::MountImage));
    }
    ui.separator();
    if item(ui, "Copy path", Some(Cmd::CopyPath)) {
        *menu = Some(Some(Cmd::CopyPath));
    }
    if item(ui, "Batch rename…", Some(Cmd::BatchRename)) {
        *menu = Some(Some(Cmd::BatchRename));
    }
    if item(ui, "Duplicate", None) {
        *menu = Some(Some(Cmd::Duplicate));
    }
    ui.menu_button(theme::mi("Create link"), |ui| {
        let kinds: &[(&str, Cmd, &str)] = if e.is_dir {
            &[
                ("Symbolic link", Cmd::CreateSymlink, "Works anywhere, including network folders; needs Developer Mode or administrator rights"),
                ("Junction", Cmd::CreateJunction, "A folder that leads to this one; local drives only, no special rights needed"),
            ]
        } else {
            &[
                ("Symbolic link", Cmd::CreateSymlink, "Points to this file by path; needs Developer Mode or administrator rights"),
                ("Hard link", Cmd::CreateHardLink, "A second name for the same file on this drive; edits show in both"),
            ]
        };
        for &(label, cmd, tip) in kinds {
            if ui.button(theme::mi(label)).on_hover_text(tip).clicked() {
                *menu = Some(Some(cmd));
            }
        }
    });
    ui.menu_button(theme::mi("Other pane"), |ui| {
        if ui.button(theme::mi("Copy to other pane")).clicked() {
            *menu = Some(Some(Cmd::CopyToOther));
        }
        if ui.button(theme::mi("Move to other pane")).clicked() {
            *menu = Some(Some(Cmd::MoveToOther));
        }
    });
    ui.menu_button(theme::mi("More"), |ui| {
        for (label, cmd) in [
            ("Copy name", Cmd::CopyName),
            ("Delete permanently", Cmd::DeletePermanently),
            ("Show in Windows Explorer", Cmd::Reveal),
            ("Windows Properties", Cmd::WindowsProperties),
        ] {
            if item(ui, label, Some(cmd)) {
                *menu = Some(Some(cmd));
            }
        }
    });
    let target = [lucis_rover_plugins::Item {
        path: e.path.clone(),
        is_dir: e.is_dir,
    }];
    let actions = crate::plugins_ui::menu_items(
        env.plugins,
        lucis_rover_plugins::Place::Context,
        Some(&target),
    );
    plugin_menu(ui, &actions, lucis_rover_plugins::Place::Context, plugin);
    ui.separator();
    for (label, cmd) in [
        ("Properties", Cmd::Properties),
        ("Show more options", Cmd::ShellMenu),
    ] {
        if item(ui, label, Some(cmd)) {
            *menu = Some(Some(cmd));
        }
    }
}

/// Plugin actions: inline when there are a few, otherwise in a "Plugins" submenu.
pub(super) fn plugin_menu(
    ui: &mut Ui,
    actions: &[crate::plugins_ui::MenuItem],
    place: lucis_rover_plugins::Place,
    out: &mut Option<(crate::plugins_ui::ActionRef, lucis_rover_plugins::Place)>,
) {
    if actions.is_empty() {
        return;
    }
    ui.separator();
    let mut items = |ui: &mut Ui| {
        for a in actions {
            let sc = a
                .shortcut
                .map(|k| ui.ctx().format_shortcut(&k))
                .unwrap_or_default();
            if ui
                .add(egui::Button::new(theme::mi_glyph(&a.title, a.icon)).shortcut_text(sc))
                .on_hover_text(format!("From the {} plugin", a.plugin_name))
                .clicked()
            {
                *out = Some((a.r.clone(), place));
            }
        }
    };
    if actions.len() <= 4 {
        items(ui);
    } else {
        ui.menu_button(theme::mi_glyph("Plugins", glyph::PLUGIN), items);
    }
}

/// Sort / Group by / View choices shared by the header and background menus.
pub(crate) fn sort_menu(ui: &mut Ui, sort: SortSpec, out: &mut Option<SortSpec>) {
    for (label, key) in [
        ("Name", SortKey::Name),
        ("Date modified", SortKey::Modified),
        ("Type", SortKey::Type),
        ("Size", SortKey::Size),
    ] {
        if ui.radio(sort.key == key, label).clicked() {
            *out = Some(SortSpec { key, ..sort });
        }
    }
    ui.separator();
    if ui.radio(sort.ascending, "Ascending").clicked() {
        *out = Some(SortSpec {
            ascending: true,
            ..sort
        });
    }
    if ui.radio(!sort.ascending, "Descending").clicked() {
        *out = Some(SortSpec {
            ascending: false,
            ..sort
        });
    }
}

pub(crate) fn group_menu(ui: &mut Ui, by: GroupBy, out: &mut Option<GroupBy>) {
    for (label, g) in [
        ("None", GroupBy::None),
        ("Type", GroupBy::Type),
        ("Date modified", GroupBy::Modified),
        ("Size", GroupBy::Size),
    ] {
        if ui.radio(by == g, label).clicked() {
            *out = Some(g);
        }
    }
}

pub(crate) fn view_menu(ui: &mut Ui, view: ViewMode, out: &mut Option<ViewMode>) {
    for v in ViewMode::ALL {
        if ui.radio(view == v, v.label()).clicked() {
            *out = Some(v);
        }
    }
}

pub(super) fn background_ui(
    ui: &mut Ui,
    body: Rect,
    context: super::context::Background<'_>,
    out: &mut Outcome,
) {
    let super::context::Background {
        s,
        tab_id,
        pane,
        view,
        basket_n,
        plugins,
    } = context;
    let bg = ui.interact(body, Id::unique(("list-bg", s, tab_id)), Sense::click());
    if bg.clicked() && !ui.input(|i| i.modifiers.command || i.modifiers.shift) {
        out.action = Some(RowAction::ClearSelection);
    }
    let sort = pane.sort();
    let group = pane.group_by();
    // Shift+right-click goes straight to the Windows menu, as in Explorer.
    let shell_bg = bg.secondary_clicked() && crate::keyhook::shift_held();
    if shell_bg {
        out.background = Some(BgAction::Cmd(Cmd::FolderShellMenu));
    }
    let bg = if shell_bg { None } else { Some(bg) };
    bg.and_then(|bg| {
        bg.context_menu(|ui| {
            let mut sort_out = None;
            let mut group_out = None;
            let mut view_out = None;
            ui.menu_button(theme::mi("View"), |ui| view_menu(ui, view, &mut view_out));
            ui.menu_button(theme::mi("Sort by"), |ui| {
                sort_menu(ui, sort, &mut sort_out)
            });
            ui.menu_button(theme::mi("Group by"), |ui| {
                group_menu(ui, group, &mut group_out)
            });
            if ui.button(theme::mi("Refresh")).clicked() {
                out.background = Some(BgAction::Cmd(Cmd::Refresh));
            }
            ui.separator();
            for (label, cmd) in [
                ("Paste", Cmd::Paste),
                ("Undo", Cmd::Undo),
                ("Redo", Cmd::Redo),
                ("New folder", Cmd::NewFolder),
                ("Select all", Cmd::SelectAll),
            ] {
                if ui
                    .add(
                        egui::Button::new(theme::mi(label))
                            .shortcut_text(shortcut_text(ui.ctx(), cmd)),
                    )
                    .clicked()
                {
                    out.background = Some(BgAction::Cmd(cmd));
                }
            }
            if basket_n > 0 {
                for (label, cmd) in [
                    (
                        format!("Copy basket here ({basket_n})"),
                        Cmd::BasketCopyHere,
                    ),
                    (
                        format!("Move basket here ({basket_n})"),
                        Cmd::BasketMoveHere,
                    ),
                ] {
                    if ui.button(theme::mi(&label)).clicked() {
                        out.background = Some(BgAction::Cmd(cmd));
                    }
                }
            }
            if crate::winops::clipboard_has_files() {
                ui.menu_button(theme::mi("Paste as link"), |ui| {
                    for (label, cmd) in [
                        ("Symbolic link", Cmd::PasteSymlink),
                        ("Hard link (files)", Cmd::PasteHardLink),
                        ("Junction (folders)", Cmd::PasteJunction),
                    ] {
                        if ui.button(theme::mi(label)).clicked() {
                            out.background = Some(BgAction::Cmd(cmd));
                        }
                    }
                });
            }
            ui.separator();
            if ui
                .add(
                    egui::Button::new(theme::mi("Open terminal here"))
                        .shortcut_text(shortcut_text(ui.ctx(), Cmd::Terminal)),
                )
                .clicked()
            {
                out.background = Some(BgAction::Cmd(Cmd::Terminal));
            }
            if ui.button(theme::mi("Find duplicate files…")).clicked() {
                out.background = Some(BgAction::Cmd(Cmd::FindDuplicates));
            }
            if ui.button(theme::mi("Disk usage…")).clicked() {
                out.background = Some(BgAction::Cmd(Cmd::DiskUsage));
            }
            if ui.button(theme::mi("Compare folders…")).clicked() {
                out.background = Some(BgAction::Cmd(Cmd::CompareFolders));
            }
            if let Some(dir) = pane.current() {
                let target = [lucis_rover_plugins::Item {
                    path: dir.to_path_buf(),
                    is_dir: true,
                }];
                let actions = crate::plugins_ui::menu_items(
                    plugins,
                    lucis_rover_plugins::Place::Background,
                    Some(&target),
                );
                plugin_menu(
                    ui,
                    &actions,
                    lucis_rover_plugins::Place::Background,
                    &mut out.plugin,
                );
            }
            ui.separator();
            if ui.button(theme::mi("Properties")).clicked() {
                out.background = Some(BgAction::Cmd(Cmd::FolderProperties));
            }
            if ui.button(theme::mi("Show more options")).clicked() {
                out.background = Some(BgAction::Cmd(Cmd::FolderShellMenu));
            }
            if let Some(v) = sort_out {
                out.background = Some(BgAction::Sort(v));
            } else if let Some(g) = group_out {
                out.background = Some(BgAction::Group(g));
            } else if let Some(v) = view_out {
                out.background = Some(BgAction::View(v));
            }
        })
    });
}
