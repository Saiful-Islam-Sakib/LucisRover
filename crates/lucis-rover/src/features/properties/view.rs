//! The Properties window: what Explorer's Properties shows plus what it hides (size on disk,
//! hard links, link targets, alternate data streams, attribute flags, owner, who has it open),
//! with a button for Windows' own Properties dialog.

use eframe::egui::{self, Id, Key, Modifiers, RichText, ScrollArea};
use lucis_rover_core::{format::format_size, path::display_path};
use std::path::PathBuf;

use crate::{
    app::App,
    props::{self, FLAGS, HIDDEN, READONLY},
    theme::{Theme, glyph},
    ui::formatting::format_time,
    ui::widgets::{ghost_button, grid_row as row, info_chip as chip, primary_button},
};

pub(crate) use super::state::Properties;
use super::state::*;

enum Act {
    Close,
    Windows,
    Refresh,
    Attr(u32, bool),
    Unblock,
    ApplyLinux,
    OpenTarget(PathBuf),
    Copy(String),
}

fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn size_text(n: u64) -> String {
    format!("{} ({} bytes)", format_size(n), group_digits(n))
}

impl App {
    /// Opens our Properties window for `paths` (the selection, or the current folder).
    pub(crate) fn open_properties(&mut self, paths: Vec<PathBuf>) {
        if let Err(error) = self.props.open(paths, &crate::ui::repaint::wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn props_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(w) = &mut self.props.window else {
            return;
        };
        let mut act = None;
        if !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            act = Some(Act::Close);
        }
        let title = match w.paths.as_slice() {
            [one] => format!(
                "{} — Properties",
                one.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| display_path(one))
            ),
            many => format!("{} items — Properties", many.len()),
        };
        let mut open = true;
        egui::Window::new(title)
            .id(Id::unique("props-window"))
            .open(&mut open)
            .default_size([540.0, 660.0])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .min_width(440.0)
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height((ui.available_height() - 52.0).max(120.0))
                    .show(ui, |ui| body(ui, w, &t, &mut act));
                ui.separator();
                ui.horizontal(|ui| {
                    if primary_button(ui, &t, glyph::CHECK, "Close").clicked() {
                        act = Some(Act::Close);
                    }
                    if ghost_button(
                        ui,
                        &t,
                        Some(glyph::PROPERTIES),
                        "Windows Properties…",
                        false,
                    )
                    .on_hover_text(
                        "Explorer's own dialog: sharing, security, previous versions and \
                             tabs added by other apps",
                    )
                    .clicked()
                    {
                        act = Some(Act::Windows);
                    }
                    if ghost_button(ui, &t, Some(glyph::REFRESH), "Refresh", false).clicked() {
                        act = Some(Act::Refresh);
                    }
                });
            });
        if !open {
            act = Some(Act::Close);
        }
        let Some(act) = act else { return };
        let paths = w.paths.clone();
        match act {
            Act::Close => self.props.close(),
            Act::Refresh => self.open_properties(paths),
            Act::Windows => {
                use crate::shellmenu::{Request, Target};
                self.shell.send(Request::Verb {
                    target: Target::Items(paths),
                    verb: "properties",
                });
            }
            Act::Attr(flag, on) => match props::set_attr(&paths[0], flag, on) {
                Err(e) => w.message = Some(format!("Couldn't change it: {e}")),
                Ok(()) => {
                    self.open_properties(paths);
                    for s in 0..2 {
                        self.pane_mut(s).refresh();
                    }
                }
            },
            Act::ApplyLinux => {
                let Some(e) = &mut w.linux else { return };
                let Some((distro, path)) = crate::wsl::linux_location(&paths[0]) else {
                    return;
                };
                let mode = (e.mode != e.base.mode).then_some(e.mode);
                let owner = (e.user != e.base.user || e.group != e.base.group)
                    .then(|| (e.user.trim().to_owned(), e.group.trim().to_owned()));
                let (recursive, as_root) = (e.recursive, e.as_root);
                let (tx, rx) = std::sync::mpsc::channel();
                let repaint = ctx.clone();
                std::thread::spawn(move || {
                    let owner = owner.as_ref().map(|(u, g)| (u.as_str(), g.as_str()));
                    let r =
                        crate::wsl::set_linux_meta(&distro, &path, mode, owner, recursive, as_root);
                    let _ = tx.send(r);
                    repaint.request_repaint();
                });
                e.busy = Some(rx);
                w.message = None;
            }
            Act::Unblock => match props::unblock(&paths[0]) {
                Err(e) => w.message = Some(format!("Couldn't unblock it: {e}")),
                Ok(()) => self.open_properties(paths),
            },
            Act::OpenTarget(directory) => {
                let side = self.active;
                self.navigate(side, directory);
            }
            Act::Copy(text) => {
                ctx.copy_text(text);
                self.notify("Copied.");
            }
        }
    }
}

fn section(ui: &mut egui::Ui, t: &Theme, title: &str) {
    crate::ui::widgets::section(ui, t, title, t.faint);
}

fn grid(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([16.0, 6.0])
        .min_col_width(110.0)
        .show(ui, add);
}

fn body(ui: &mut egui::Ui, w: &mut PropsWindow, t: &Theme, act: &mut Option<Act>) {
    let (item, totals) = (w.facts.item.clone(), w.facts.totals.clone());
    if let Some(m) = &w.message {
        ui.colored_label(t.danger, m);
    }
    if let Some(error) = totals.errors.first() {
        ui.colored_label(t.danger, format!("Couldn't read {error}"))
            .on_hover_ui(|ui| {
                ui.label("Sizes and counts may be incomplete.");
                for error in totals.errors.iter().skip(1) {
                    ui.label(error);
                }
            });
    }
    let single = w.paths.len() == 1;
    let path = &w.paths[0];
    let is_dir = item.as_ref().is_some_and(|item| item.is_dir);
    let unavailable = single && item.is_none() && !w.reading;
    let counting = w.reading;
    let spinner = |ui: &mut egui::Ui| {
        if counting {
            ui.add(egui::Spinner::new().size(12.0));
        }
    };

    section(ui, t, "GENERAL");
    grid(ui, "props-general", |ui| {
        if single {
            row(ui, t, "Name", |ui| {
                ui.label(
                    RichText::new(path.file_name().unwrap_or_default().to_string_lossy()).strong(),
                );
            });
            let kind = if item.is_none() {
                if w.reading {
                    "Loading..."
                } else {
                    "Unavailable"
                }
                .to_owned()
            } else if is_dir {
                "File folder".to_owned()
            } else {
                path.extension()
                    .map(|e| format!("{} File", e.to_string_lossy().to_uppercase()))
                    .unwrap_or_else(|| "File".to_owned())
            };
            row(ui, t, "Type", |ui| {
                ui.label(kind);
            });
        } else {
            row(ui, t, "Selection", |ui| {
                ui.label(format!("{} items", w.paths.len()));
            });
        }
        let location = path.parent().map(display_path).unwrap_or_default();
        row(ui, t, "Location", |ui| {
            ui.add(egui::Label::new(&location).wrap());
            if ui
                .small_button("Copy path")
                .on_hover_text("Copy the full path")
                .clicked()
            {
                *act = Some(Act::Copy(if single {
                    display_path(path)
                } else {
                    location.clone()
                }));
            }
        });
        let (size, on_disk) = match (&item, single && !is_dir) {
            (Some(i), true) => (i.size, i.on_disk.unwrap_or(totals.on_disk)),
            _ => (totals.size, totals.on_disk),
        };
        row(ui, t, "Size", |ui| {
            ui.label(if unavailable {
                "Unavailable".to_owned()
            } else {
                size_text(size)
            });
            spinner(ui);
        });
        row(ui, t, "Size on disk", |ui| {
            ui.label(if unavailable {
                "Unavailable".to_owned()
            } else {
                size_text(on_disk)
            });
            spinner(ui);
            if !counting && size > 0 && on_disk < size {
                ui.label(
                    RichText::new(format!("saves {}", format_size(size - on_disk))).color(t.muted),
                );
            }
        });
        if is_dir || !single {
            row(ui, t, "Contains", |ui| {
                ui.label(format!(
                    "{} files, {} folders",
                    group_digits(totals.files),
                    group_digits(totals.folders)
                ));
                spinner(ui);
            });
            if totals.unreadable > 0 {
                row(ui, t, "Couldn't read", |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} items; totals leave them out",
                            totals.unreadable
                        ))
                        .color(t.muted),
                    );
                });
            }
        }
        if let Some(i) = &item {
            for (label, time) in [
                ("Created", i.created),
                ("Modified", i.modified),
                ("Accessed", i.accessed),
            ] {
                if let Some(time) = time {
                    row(ui, t, label, |ui| {
                        ui.label(format_time(time));
                    });
                }
            }
        }
    });

    let Some(i) = item else {
        if single && w.reading {
            ui.add(egui::Spinner::new());
        }
        return;
    };

    if let Some(meta) = &i.linux {
        linux_section(ui, w, t, meta, act);
        return;
    }

    section(ui, t, "ATTRIBUTES");
    ui.horizontal(|ui| {
        for (flag, label) in [(READONLY, "Read-only"), (HIDDEN, "Hidden")] {
            let mut on = i.attrs & flag != 0;
            if ui.checkbox(&mut on, label).changed() {
                *act = Some(Act::Attr(flag, on));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        let mut seen = Vec::new();
        for &(flag, label, tip) in FLAGS {
            if i.attrs & flag != 0 && !seen.contains(&label) {
                seen.push(label);
                chip(ui, t, label).on_hover_text(tip);
            }
        }
    });

    if i.reparse.is_some() || i.links.is_some_and(|n| n > 1) || i.file_id.is_some() {
        section(ui, t, "LINKS");
        grid(ui, "props-links", |ui| {
            if let Some(reparse) = &i.reparse {
                row(ui, t, "Kind", |ui| {
                    ui.label(&reparse.kind);
                });
                if let Some(target) = &reparse.target {
                    row(ui, t, "Points to", |ui| {
                        ui.add(egui::Label::new(display_path(&target.path)).wrap());
                        let directory = match &target.state {
                            props::TargetState::Directory => Some(target.resolved.clone()),
                            _ => target.resolved.parent().map(PathBuf::from),
                        };
                        if ui
                            .add_enabled(directory.is_some(), egui::Button::new("Go there").small())
                            .clicked()
                            && let Some(directory) = directory
                        {
                            *act = Some(Act::OpenTarget(directory));
                        }
                        match &target.state {
                            props::TargetState::Missing => {
                                ui.colored_label(t.danger, "missing");
                            }
                            props::TargetState::Unavailable(error) => {
                                ui.colored_label(t.warn, "unavailable").on_hover_text(error);
                            }
                            props::TargetState::Directory | props::TargetState::File => {}
                        }
                    });
                }
            }
            if let Some(n) = i.links.filter(|_| !i.is_dir) {
                row(ui, t, "Hard links", |ui| {
                    ui.label(if n > 1 {
                        format!("{n} names share this file's data; deleting one keeps the others")
                    } else {
                        "1 (only this name)".to_owned()
                    });
                });
            }
            if let Some(id) = &i.file_id {
                row(ui, t, "File ID", |ui| {
                    ui.label(RichText::new(id).monospace().size(t.small()));
                });
            }
        });
    }

    if !i.streams.is_empty() {
        section(ui, t, "ALTERNATE DATA STREAMS");
        grid(ui, "props-streams", |ui| {
            for (name, size) in &i.streams {
                row(ui, t, name, |ui| {
                    ui.label(format_size(*size));
                    if name == "Zone.Identifier" {
                        ui.label(
                            RichText::new("Downloaded from the internet or another computer")
                                .color(t.muted),
                        );
                        if ui
                            .small_button("Unblock")
                            .on_hover_text("Remove the mark so Windows stops warning about it")
                            .clicked()
                        {
                            *act = Some(Act::Unblock);
                        }
                    }
                });
            }
        });
    }

    section(ui, t, "SECURITY AND USE");
    grid(ui, "props-security", |ui| {
        row(ui, t, "Owner", |ui| {
            ui.label(i.owner.as_deref().unwrap_or("Unknown"));
        });
        if !i.is_dir {
            row(ui, t, "Open in", |ui| {
                if i.holders.is_empty() {
                    ui.label(RichText::new("No other program").color(t.muted));
                } else {
                    ui.label(i.holders.join(", "));
                }
            });
        }
    });
}

fn linux_section(
    ui: &mut egui::Ui,
    w: &mut PropsWindow,
    t: &Theme,
    meta: &Result<crate::wsl::LinuxMeta, String>,
    act: &mut Option<Act>,
) {
    use crate::wsl::{mode_text, valid_account};
    section(ui, t, "LINUX");
    let m = match meta {
        Ok(m) => m,
        Err(e) => {
            ui.colored_label(t.danger, format!("Couldn't read Linux details: {e}"));
            return;
        }
    };
    grid(ui, "props-linux", |ui| {
        row(ui, t, "Kind", |ui| {
            ui.label(m.kind.as_str());
        });
        row(ui, t, "Permissions", |ui| {
            ui.label(RichText::new(format!("{}  ({:04o})", mode_text(m.mode), m.mode)).monospace());
        });
        row(ui, t, "Owner", |ui| {
            ui.label(format!("{} (uid {})", m.user, m.uid));
        });
        row(ui, t, "Group", |ui| {
            ui.label(format!("{} (gid {})", m.group, m.gid));
        });
        if let Some(target) = &m.target {
            row(ui, t, "Points to", |ui| {
                ui.label(RichText::new(target).monospace());
            });
        }
        row(ui, t, "Inode", |ui| {
            ui.label(format!("{} · {} hard link(s)", m.inode, m.links));
        });
        row(ui, t, "File system", |ui| {
            ui.label(format!("{} · names are case-sensitive", m.fs));
        });
        for (k, v) in &m.xattrs {
            row(ui, t, "Attribute", |ui| {
                ui.label(
                    RichText::new(format!("{k} = {v}"))
                        .monospace()
                        .size(t.small()),
                );
            });
        }
    });

    let e = w.linux.get_or_insert_with(|| LinuxEdit {
        base: m.clone(),
        mode: m.mode,
        user: m.user.clone(),
        group: m.group.clone(),
        recursive: false,
        as_root: false,
        busy: None,
    });
    if let Some(rx) = &e.busy {
        match rx.try_recv() {
            Ok(Ok(())) => {
                e.busy = None;
                *act = Some(Act::Refresh);
            }
            Ok(Err(msg)) => {
                e.busy = None;
                w.message = Some(msg);
            }
            Err(_) => {}
        }
    }
    section(ui, t, "CHANGE PERMISSIONS AND OWNER");
    egui::Grid::new("props-chmod")
        .num_columns(4)
        .spacing([18.0, 4.0])
        .show(ui, |ui| {
            ui.label("");
            for h in ["Read", "Write", "Execute"] {
                ui.label(RichText::new(h).color(t.muted));
            }
            ui.end_row();
            for (who, shift) in [("Owner", 6), ("Group", 3), ("Others", 0)] {
                ui.label(RichText::new(who).color(t.muted));
                for bit in [4u32, 2, 1] {
                    let mask = bit << shift;
                    let mut on = e.mode & mask != 0;
                    if ui.checkbox(&mut on, "").changed() {
                        e.mode ^= mask;
                    }
                }
                ui.end_row();
            }
        });
    ui.horizontal(|ui| {
        for (mask, label, tip) in [
            (0o4000, "Set user ID", "Runs as the file's owner"),
            (
                0o2000,
                "Set group ID",
                "Runs as the group; in folders, new items get the folder's group",
            ),
            (
                0o1000,
                "Sticky",
                "In folders: only owners can delete or rename their items",
            ),
        ] {
            let mut on = e.mode & mask != 0;
            if ui.checkbox(&mut on, label).on_hover_text(tip).changed() {
                e.mode ^= mask;
            }
        }
    });
    ui.label(
        RichText::new(format!("{}  ({:04o})", mode_text(e.mode), e.mode))
            .monospace()
            .color(t.muted),
    );
    ui.horizontal(|ui| {
        ui.label("Owner");
        ui.add(egui::TextEdit::singleline(&mut e.user).desired_width(110.0));
        ui.label("Group");
        ui.add(egui::TextEdit::singleline(&mut e.group).desired_width(110.0));
    });
    ui.horizontal(|ui| {
        if m.kind == "directory" {
            ui.checkbox(&mut e.recursive, "Also everything inside");
        }
        ui.checkbox(&mut e.as_root, "As root")
            .on_hover_text("Needed to change the owner, or files you don't own");
    });
    let accounts_ok = valid_account(e.user.trim()) && valid_account(e.group.trim());
    let changed = e.mode != e.base.mode || e.user != e.base.user || e.group != e.base.group;
    ui.horizontal(|ui| {
        let busy = e.busy.is_some();
        if ui
            .add_enabled(changed && accounts_ok && !busy, egui::Button::new("Apply"))
            .on_disabled_hover_text(if accounts_ok {
                "Nothing changed yet"
            } else {
                "Owner and group must be Linux names (lower case) or numbers"
            })
            .clicked()
        {
            *act = Some(Act::ApplyLinux);
        }
        if busy {
            ui.spinner();
        }
    });
}
