//! The file list from the approved design: a custom, virtualized Details view (sortable,
//! resizable columns, group headers, optional checkboxes) and icon grids (small/medium/large).
//! Only visible rows are laid out, so folders with 100k+ items stay smooth.

use eframe::egui::{
    self, FontId, Id, Pos2, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
};
use lucis_rover_core::{
    entry::Entry,
    format::{format_size, format_time},
    group::GroupBy,
    pane::{GroupRun, Pane},
    sort::{SortKey, SortSpec},
};

use crate::{
    app::App,
    commands::{Cmd, shortcut_text},
    fonts,
    icons::Icons,
    ops_ui::RenameResult,
    settings::{ClickMode, Settings, ViewMode},
    theme::{self, Theme, glyph},
};

const HEADER_H: f32 = 32.0;
const PAD_X: f32 = 16.0;
const ROW_PAD: f32 = 12.0;
const MIN_NAME: f32 = 160.0;
/// Pane widths below which the Type, then the Date column are dropped (as in the mockup).
const HIDE_TYPE_BELOW: f32 = 640.0;
const HIDE_DATE_BELOW: f32 = 430.0;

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
enum BgAction {
    Cmd(Cmd),
    Sort(SortSpec),
    Group(GroupBy),
    View(ViewMode),
}

#[derive(Default)]
struct Outcome {
    rename: Option<RenameResult>,
    non_ascii: String,
    sort: Option<SortSpec>,
    action: Option<RowAction>,
    menu: Option<Option<Cmd>>,
    background: Option<BgAction>,
    columns: Option<[f32; 3]>,
    tip: Option<std::path::PathBuf>,
    cursor_rect: Option<Rect>,
    drag_start: Option<usize>,
    drop: Option<std::path::PathBuf>,
    tag: Option<crate::tags_ui::TagMenu>,
    plugin: Option<(crate::plugins_ui::ActionRef, lucis_rover_plugins::Place)>,
    plugin_column: Option<String>,
}

#[derive(Clone, Copy)]
enum Row {
    Header(usize),
    /// `count` items starting at view position `start`.
    Items(usize, usize),
}

/// Rows of the virtual list with their y offsets. Flat (ungrouped) layouts are computed on the
/// fly so a 100k-item folder doesn't allocate per frame.
enum Layout {
    Flat {
        len: usize,
        cols: usize,
        h: f32,
    },
    Grouped {
        rows: Vec<(f32, Row)>,
        total: f32,
        h: f32,
    },
}

impl Layout {
    fn new(len: usize, groups: &[GroupRun], cols: usize, h: f32, header_h: f32) -> Self {
        if groups.is_empty() {
            return Layout::Flat { len, cols, h };
        }
        let mut rows = Vec::new();
        let mut y = 0.0;
        for (g, run) in groups.iter().enumerate() {
            rows.push((y, Row::Header(g)));
            y += header_h;
            let mut i = 0;
            while i < run.len {
                let n = cols.min(run.len - i);
                rows.push((y, Row::Items(run.start + i, n)));
                y += h;
                i += n;
            }
        }
        Layout::Grouped { rows, total: y, h }
    }

    fn total(&self) -> f32 {
        match self {
            Layout::Flat { len, cols, h } => len.div_ceil(*cols) as f32 * h,
            Layout::Grouped { total, .. } => *total,
        }
    }

    /// Rows intersecting `top..bottom`, with their y offset and height.
    fn visible(&self, top: f32, bottom: f32, header_h: f32) -> Vec<(f32, f32, Row)> {
        match self {
            Layout::Flat { len, cols, h } => {
                let n = len.div_ceil(*cols);
                let first = ((top / h).floor().max(0.0) as usize).min(n);
                let last = ((bottom / h).ceil().max(0.0) as usize).min(n);
                (first..last)
                    .map(|r| {
                        let start = r * cols;
                        (
                            r as f32 * h,
                            *h,
                            Row::Items(start, (*cols).min(len - start)),
                        )
                    })
                    .collect()
            }
            Layout::Grouped { rows, .. } => {
                let first = rows.partition_point(|(y, _)| *y < top).saturating_sub(1);
                rows[first..]
                    .iter()
                    .take_while(|(y, _)| *y < bottom)
                    .map(|&(y, row)| {
                        let rh = match row {
                            Row::Header(_) => header_h,
                            Row::Items(..) => self.item_h(),
                        };
                        (y, rh, row)
                    })
                    .collect()
            }
        }
    }

    fn item_h(&self) -> f32 {
        match self {
            Layout::Flat { h, .. } | Layout::Grouped { h, .. } => *h,
        }
    }

    /// The y range of the row holding view position `pos`.
    fn span_of(&self, pos: usize) -> Option<(f32, f32)> {
        match self {
            Layout::Flat { cols, h, len } => {
                (pos < *len).then(|| ((pos / cols) as f32 * h, (pos / cols + 1) as f32 * h))
            }
            Layout::Grouped { rows, total, .. } => {
                rows.iter().enumerate().find_map(|(i, (y, r))| {
                    matches!(r, Row::Items(s, n) if (*s..*s + *n).contains(&pos))
                        .then(|| (*y, rows.get(i + 1).map(|(ny, _)| *ny).unwrap_or(*total)))
                })
            }
        }
    }
}

/// Tile geometry for the icon views: (tile width, tile height, icon size).
fn tile_of(view: ViewMode, t: &Theme) -> (f32, f32, f32) {
    match view {
        ViewMode::Details => (0.0, t.row, 22.0),
        ViewMode::SmallIcons => (250.0, (t.row - 6.0).max(28.0), 18.0),
        ViewMode::MediumIcons => (112.0, 118.0, 52.0),
        ViewMode::LargeIcons => (156.0, 170.0, 96.0),
        // The width is the whole column; see `list_ui`.
        ViewMode::Columns => (0.0, (t.row - 4.0).max(28.0), 18.0),
    }
}

/// The name shown for `e`, hiding known extensions when that setting is on.
pub(crate) fn shown_name<'a>(e: &'a Entry, settings: &Settings) -> &'a str {
    if settings.hide_extensions
        && !e.is_dir
        && !e.extension.is_empty()
        && crate::win::is_known_extension(&e.extension)
    {
        let cut = e.display_name.len() - e.extension.len() - 1;
        if e.display_name.is_char_boundary(cut) && cut > 0 {
            return &e.display_name[..cut];
        }
    }
    &e.display_name
}

fn name_color(e: &Entry, settings: &Settings, t: &Theme) -> egui::Color32 {
    if settings.color_compressed && e.encrypted {
        t.encrypted
    } else if settings.color_compressed && e.compressed {
        t.compressed
    } else if e.hidden || e.system {
        t.muted
    } else {
        t.text
    }
}

/// Paints the item's shell icon (or thumbnail) centered in `rect`, with built-in art as fallback.
pub(crate) fn paint_icon(ui: &Ui, rect: Rect, e: &Entry, t: &Theme, icons: &Icons) {
    let ppp = ui.ctx().pixels_per_point();
    let px = rect.height() * ppp;
    let thumb = match px {
        p if p > 128.0 => 256,
        p if p > 40.0 => 128,
        _ => 0,
    };
    let media = matches!(
        e.extension.as_str(),
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "bmp"
            | "webp"
            | "heic"
            | "tif"
            | "tiff"
            | "ico"
            | "mp4"
            | "mkv"
            | "mov"
            | "avi"
            | "webm"
            | "wmv"
    );
    // Simple icons keep picture and video thumbnails but skip Windows' type icons.
    let tex = if t.simple_icons && !(thumb > 0 && media) {
        None
    } else {
        icons.texture(e, thumb)
    };
    if let Some(tex) = tex {
        let size = ui
            .ctx()
            .tex_manager()
            .read()
            .meta(tex)
            .map(|m| m.resolution);
        let r = match size {
            Some([w, h]) if w > 0 && h > 0 => {
                let (w, h) = (w as f32, h as f32);
                // Icons keep their native size up to the slot; thumbnails fit the slot.
                let scale = (rect.width() / w).min(rect.height() / h);
                Rect::from_center_size(rect.center(), Vec2::new(w, h) * scale)
            }
            _ => rect,
        };
        ui.painter().image(
            tex,
            r,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else if e.is_dir {
        theme::paint_folder(ui, rect, t);
    } else {
        theme::paint_file_badge(ui, rect, &e.extension, t);
    }
    if e.hidden || e.system {
        // Explorer fades hidden items' icons.
        ui.painter()
            .rect_filled(rect.expand(1.0), 0, t.surface.gamma_multiply(0.45));
    }
    if e.is_link {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() - 1.0, rect.bottom() - 10.0),
            Vec2::splat(11.0),
        );
        ui.painter().rect(
            r,
            2,
            t.surface,
            Stroke::new(1.0, t.line),
            StrokeKind::Inside,
        );
        theme::paint_glyph(ui, r.center(), '\u{E71B}', 8.0, t.accent);
    }
}

fn file_tip(e: &Entry) -> String {
    let mut lines = vec![format!("Type: {}", e.type_label())];
    if let Some(size) = e.size {
        lines.push(format!("Size: {}", format_size(size)));
    }
    if let Some(m) = e.modified {
        lines.push(format!("Date modified: {}", format_time(m)));
    }
    lines.join("\n")
}

/// The right-click menu for items; `menu` receives `Some(cmd)` or `None` for "Open".
/// Laid out like Windows 11: an icon row for clipboard actions, common verbs, then the rest in
/// "More" so the menu fits on small windows.
fn item_menu(
    ui: &mut Ui,
    e: &Entry,
    menu: &mut Option<Option<Cmd>>,
    tags: &crate::tags::Tags,
    tag: &mut Option<crate::tags_ui::TagMenu>,
    plugin: &mut Option<(crate::plugins_ui::ActionRef, lucis_rover_plugins::Place)>,
    diff_pick: Option<&std::path::Path>,
) {
    let ctx = ui.ctx().clone();
    let item = |ui: &mut Ui, label: &str, cmd: Option<Cmd>| {
        let sc = cmd.map(|c| shortcut_text(&ctx, c)).unwrap_or_default();
        ui.add(egui::Button::new(theme::mi(label)).shortcut_text(sc))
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
            if theme::icon_button(ui, g, true).on_hover_text(tip).clicked() {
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
    let actions = crate::plugins_ui::menu_items(lucis_rover_plugins::Place::Context, Some(&target));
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
fn plugin_menu(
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

impl App {
    pub(crate) fn file_view(&mut self, ui: &mut Ui, s: usize) {
        // A rename whose item is no longer listed here (navigated away, deleted) is dropped.
        if let Some(r) = &self.sides[s].rename
            && self.pane(s).find(&r.path).is_none()
            && !matches!(
                self.pane(s).state(),
                lucis_rover_core::pane::LoadState::Loading
            )
        {
            self.sides[s].rename = None;
        }
        let t = Theme::get(ui.ctx());
        if self.sides[s].tabs.active().view == ViewMode::Columns {
            self.column_view(ui, s);
        } else {
            self.file_list(ui, s, &t);
        }
    }

    /// The current folder's items in the tab's view mode (also the middle of column view).
    pub(crate) fn file_list(&mut self, ui: &mut Ui, s: usize, t: &Theme) {
        let scroll_to = self.pane_mut(s).take_scroll_request();
        let view = self.sides[s].tabs.active().view;
        let out = self.list_ui(ui, s, view, scroll_to, t);
        self.apply_outcome(s, out);
    }

    fn list_ui(
        &mut self,
        ui: &mut Ui,
        s: usize,
        view: ViewMode,
        scroll_to: Option<usize>,
        t: &Theme,
    ) -> Outcome {
        let mut out = Outcome::default();
        let full = ui.available_rect_before_wrap();
        let details = view == ViewMode::Details;
        let columns = view == ViewMode::Columns;
        // Small icons and column view share the one-line row layout.
        let one_line = columns || view == ViewMode::SmallIcons;
        let pad = if columns { 6.0 } else { PAD_X };
        let area = Rect::from_x_y_ranges(full.left() + pad..=full.right() - pad, full.y_range());
        let settings = &self.settings;
        let icons = &self.icons;
        let plugin_cache = &self.plugins.columns;
        let plugin_wake = crate::ui::repaint::wake(&self.ctx);
        let tags = &self.tags;
        let diff_pick = self.diff_pick.as_deref();
        let basket_n = self.basket.len();
        let folder_sizes = &self.folder_sizes;
        let tips_on = settings.folder_tips;
        let dragging = self
            .drag
            .as_ref()
            .map(|d| d.paths.as_slice())
            .or(self.external_drag.as_deref());
        let side = &mut self.sides[s];
        let tab_id = side.tabs.active().id;
        let pane = &side.tabs.active().pane;
        let rename = &mut side.rename;
        let content_terms = side.tabs.active().search.content_terms.clone();
        let content_terms = if pane.is_results() {
            content_terms
        } else {
            Vec::new()
        };

        // Columns (Details only): name takes the remainder.
        let mut cols = settings.columns;
        let show_type = area.width() >= HIDE_TYPE_BELOW;
        let results = pane.is_results();
        let base = pane
            .current()
            .filter(|_| !crate::tags::is_tag_query(&side.tabs.active().search.text))
            .map(std::path::Path::to_path_buf);
        let base = base.as_deref();
        let git = if settings.git_status {
            base.and_then(|b| self.git.view(b))
        } else {
            None
        };
        let cmp = self.compare.as_ref().and_then(|c| c.view(s, base));
        let show_date = area.width() >= HIDE_DATE_BELOW;
        let meta_w = |c: &[f32; 3]| {
            (if show_date { c[0] } else { 0.0 }) + (if show_type { c[1] } else { 0.0 }) + c[2]
        };
        // Plugin columns sit between Type and Size; they're dropped first when space is short.
        let mut plugin_cols = if details && show_type {
            crate::plugins_ui::columns_for(
                &settings.plugin_columns_hidden,
                &mut (0..pane.len()).map(|i| pane.entry(i)),
            )
        } else {
            Vec::new()
        };
        while !plugin_cols.is_empty()
            && area.width()
                - 2.0 * ROW_PAD
                - meta_w(&cols)
                - plugin_cols.iter().map(|c| c.width).sum::<f32>()
                < MIN_NAME + 60.0
        {
            plugin_cols.pop();
        }
        let plugin_w: f32 = plugin_cols.iter().map(|c| c.width).sum();
        let name_w = (area.width() - 2.0 * ROW_PAD - meta_w(&cols) - plugin_w).max(MIN_NAME);

        let mut body = area;
        if details {
            let header = Rect::from_min_size(area.min, Vec2::new(area.width(), HEADER_H));
            body.min.y = header.bottom();
            let available = if details {
                crate::plugins_ui::all_columns(&settings.plugin_columns_hidden)
            } else {
                Vec::new()
            };
            Self::header_ui(
                ui,
                header,
                name_w,
                &mut cols,
                (show_date, show_type),
                (&plugin_cols, &available),
                pane,
                &mut out,
                t,
            );
            if cols != settings.columns {
                out.columns = Some(cols);
            }
        }

        let (mut tile_w, tile_h, icon) = tile_of(view, t);
        if columns {
            tile_w = body.width();
        }
        let per_row = if details {
            1
        } else {
            ((body.width() / tile_w).floor() as usize).max(1)
        };
        side.grid_cols = if details || columns { 0 } else { per_row };
        let header_h = if details { t.row } else { 36.0 };
        let layout = Layout::new(pane.len(), pane.groups(), per_row, tile_h, header_h);
        let total = layout.total();

        // Background: empty-space clicks clear the selection; right-click shows the folder menu.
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

        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_x_y_ranges(
                    full.left()..=full.right(),
                    body.y_range(),
                ))
                .accessibility_role(egui::accesskit::Role::List)
                .accessibility_label("Files"),
        );
        let mut scroll = ScrollArea::vertical()
            .id_salt(("list", tab_id))
            .auto_shrink(false);
        if let Some(pos) = scroll_to
            && let Some((y0, y1)) = layout.span_of(pos)
        {
            let (offset, view_h) = side.scroll;
            let header_room = if pane.groups().is_empty() {
                0.0
            } else {
                header_h
            };
            if y0 - header_room < offset {
                scroll = scroll.vertical_scroll_offset((y0 - header_room).max(0.0));
            } else if y1 > offset + view_h {
                scroll = scroll.vertical_scroll_offset(y1 - view_h);
            }
        }
        let checkboxes = settings.checkboxes;
        let single = settings.click == ClickMode::Single;
        let any_selected = pane.selection_summary().0 > 0;
        let cursor = pane.cursor_pos();
        let output = scroll.show_viewport(&mut child, |ui, viewport| {
            ui.set_min_size(Vec2::new(full.width(), total));
            let origin = Pos2::new(area.left(), ui.max_rect().top());
            for (y, h, row) in layout.visible(viewport.top(), viewport.bottom(), header_h) {
                match row {
                    Row::Header(g) => {
                        let run = &pane.groups()[g];
                        let rect = Rect::from_min_size(
                            origin + Vec2::new(0.0, y),
                            Vec2::new(area.width(), h),
                        );
                        let resp =
                            ui.interact(rect, Id::unique(("group", s, tab_id, g)), Sense::click());
                        if resp.hovered() {
                            theme::gloss_fill(ui.painter(), rect, 5.0, t.hover, t);
                        }
                        let font = FontId::new(t.label(), fonts::semibold());
                        let g1 = theme::galley(ui, &run.label, font, t.text, rect.width() * 0.6);
                        let gx = rect.left() + ROW_PAD;
                        let gy = rect.center().y - g1.size().y / 2.0;
                        let gw = g1.size().x;
                        ui.painter().galley(Pos2::new(gx, gy), g1, t.text);
                        let count = theme::galley(
                            ui,
                            &format!("{}", run.len),
                            FontId::proportional(t.small()),
                            t.muted,
                            80.0,
                        );
                        let cx = gx + gw + 8.0;
                        let cw = count.size().x;
                        ui.painter().galley(
                            Pos2::new(cx, rect.center().y - count.size().y / 2.0),
                            count,
                            t.muted,
                        );
                        ui.painter().hline(
                            cx + cw + 10.0..=rect.right() - ROW_PAD,
                            rect.center().y,
                            Stroke::new(1.0, t.line),
                        );
                        if resp.on_hover_text("Click to select this group").clicked() {
                            out.action = Some(RowAction::SelectRange(run.start, run.len));
                        }
                    }
                    Row::Items(start, n) => {
                        for k in 0..n {
                            let pos = start + k;
                            let e = pane.entry(pos);
                            if !e.display_name.is_ascii() {
                                out.non_ascii.push_str(&e.display_name);
                            }
                            let rect = if details {
                                Rect::from_min_size(
                                    origin + Vec2::new(0.0, y),
                                    Vec2::new(area.width(), h),
                                )
                            } else {
                                Rect::from_min_size(
                                    origin + Vec2::new(k as f32 * tile_w, y),
                                    Vec2::new(tile_w, h),
                                )
                                .shrink(2.0)
                            };
                            let resp = ui.interact(
                                rect,
                                Id::unique(("item", s, tab_id, pos)),
                                Sense::click_and_drag(),
                            );
                            let selected = pane.is_selected(pos);
                            crate::accessibility::set_node(
                                ui,
                                resp.id,
                                egui::accesskit::Role::ListItem,
                                format!(
                                    "{} {}",
                                    if e.is_dir { "Folder" } else { "File" },
                                    e.display_name
                                ),
                                Some(selected),
                                None,
                            );
                            let hovered = resp.hovered();
                            let painter = ui.painter();
                            let rr = t.round(5.0, rect.height());
                            if selected {
                                theme::gloss_fill(painter, rect, rr, t.selected, t);
                                if t.liquid.is_some() && (details || columns) {
                                    theme::glass_panel(painter, rect, rr, t, 0.0);
                                } else if details {
                                    let inset = (h * 0.25).round();
                                    let bar = Rect::from_x_y_ranges(
                                        rect.left()..=rect.left() + 3.0,
                                        rect.top() + inset..=rect.bottom() - inset,
                                    );
                                    painter.rect_filled(bar, 2, t.accent);
                                } else if !columns {
                                    painter.rect_stroke(
                                        rect,
                                        5,
                                        Stroke::new(1.0, t.accent.gamma_multiply(0.6)),
                                        StrokeKind::Inside,
                                    );
                                }
                            } else if hovered {
                                theme::gloss_fill(painter, rect, rr, t.hover, t);
                            }
                            if cursor == Some(pos) {
                                out.cursor_rect = Some(rect);
                            }
                            if cursor == Some(pos) && !selected {
                                painter.rect_stroke(
                                    rect,
                                    5,
                                    Stroke::new(1.0, t.faint),
                                    StrokeKind::Inside,
                                );
                            }

                            // Checkbox (Explorer's "Use check boxes to select items").
                            let show_box = checkboxes && (hovered || selected || any_selected);
                            let box_rect = if details {
                                Rect::from_center_size(
                                    Pos2::new(rect.left() + ROW_PAD + 8.0, rect.center().y),
                                    Vec2::splat(16.0),
                                )
                            } else {
                                Rect::from_min_size(
                                    rect.min + Vec2::new(6.0, 6.0),
                                    Vec2::splat(16.0),
                                )
                            };
                            if show_box {
                                if selected {
                                    painter.rect_filled(box_rect, 3, t.accent);
                                    theme::paint_glyph(
                                        ui,
                                        box_rect.center(),
                                        glyph::CHECK,
                                        10.0,
                                        t.on_accent(),
                                    );
                                } else {
                                    painter.rect(
                                        box_rect,
                                        3,
                                        t.surface,
                                        Stroke::new(1.0, t.faint),
                                        StrokeKind::Inside,
                                    );
                                }
                            }
                            let name = shown_name(e, settings);
                            let gs = git.and_then(|g| g.status(&e.path));
                            let cs = cmp.as_ref().and_then(|c| c.status(&e.path));
                            let color = if gs == Some(crate::git::GitStatus::Ignored) {
                                t.faint
                            } else {
                                name_color(e, settings, t)
                            };
                            let renaming = rename.as_ref().is_some_and(|r| r.path == e.path);
                            let mut elided = false;
                            let name_rect;
                            let tagged = tags.of(&e.path);
                            if details {
                                let mut x = rect.left() + ROW_PAD;
                                if checkboxes {
                                    x += 26.0;
                                }
                                let icon_rect = Rect::from_center_size(
                                    Pos2::new(x + 12.0, rect.center().y),
                                    Vec2::new(24.0, (h - 10.0).min(26.0)),
                                );
                                paint_icon(ui, icon_rect, e, t, icons);
                                x += 24.0 + 11.0;
                                let mut name_right = rect.left() + ROW_PAD + name_w - 8.0;
                                name_right -= crate::git::badge(
                                    ui,
                                    name_right,
                                    rect.center().y,
                                    gs,
                                    e.is_dir,
                                    t,
                                );
                                name_right -= crate::compare_ui::badge(
                                    ui,
                                    name_right,
                                    rect.center().y,
                                    cs,
                                    e.is_dir,
                                    t,
                                );
                                name_right -= crate::tags_ui::dots(
                                    ui,
                                    name_right,
                                    rect.center().y,
                                    &tagged,
                                    t,
                                );
                                name_right = name_right.max(x + 20.0);
                                name_rect = Rect::from_x_y_ranges(x..=name_right, rect.y_range());
                                if !renaming {
                                    elided = theme::paint_text(
                                        ui,
                                        name_rect,
                                        name,
                                        FontId::proportional(t.font),
                                        color,
                                        false,
                                    );
                                }
                                let mut mx = rect.left() + ROW_PAD + name_w;
                                let meta = FontId::proportional(t.font - 2.0);
                                if show_date {
                                    let r = Rect::from_x_y_ranges(
                                        mx..=mx + cols[0] - 10.0,
                                        rect.y_range(),
                                    );
                                    theme::paint_text(
                                        ui,
                                        r,
                                        &e.modified.map(format_time).unwrap_or_default(),
                                        meta.clone(),
                                        t.muted,
                                        false,
                                    );
                                    mx += cols[0];
                                }
                                if show_type {
                                    let r = Rect::from_x_y_ranges(
                                        mx..=mx + cols[1] - 10.0,
                                        rect.y_range(),
                                    );
                                    theme::paint_text(
                                        ui,
                                        r,
                                        &if results {
                                            result_folder(base, &e.path)
                                        } else {
                                            e.type_label()
                                        },
                                        meta.clone(),
                                        t.muted,
                                        false,
                                    );
                                    mx += cols[1];
                                }
                                for c in &plugin_cols {
                                    if c.wants(e)
                                        && let Some(v) = plugin_cache.value(&plugin_wake, c, e)
                                    {
                                        let r = Rect::from_x_y_ranges(
                                            mx..=mx + c.width - 10.0,
                                            rect.y_range(),
                                        );
                                        theme::paint_text(
                                            ui,
                                            r,
                                            &v,
                                            meta.clone(),
                                            t.muted,
                                            c.right,
                                        );
                                    }
                                    mx += c.width;
                                }
                                let r = Rect::from_x_y_ranges(
                                    mx..=rect.right() - ROW_PAD - 7.0,
                                    rect.y_range(),
                                );
                                theme::paint_text(
                                    ui,
                                    r,
                                    &match e.size {
                                        Some(s) => format_size(s),
                                        None if e.is_dir && folder_sizes.pending(&e.path) => {
                                            "…".to_owned()
                                        }
                                        None => String::new(),
                                    },
                                    meta,
                                    t.muted,
                                    true,
                                );
                            } else if one_line {
                                let mut x = rect.left() + 8.0;
                                if checkboxes {
                                    x += 22.0;
                                }
                                let icon_rect = Rect::from_center_size(
                                    Pos2::new(x + icon / 2.0, rect.center().y),
                                    Vec2::splat(icon),
                                );
                                paint_icon(ui, icon_rect, e, t, icons);
                                let right = if columns && e.is_dir {
                                    theme::paint_glyph(
                                        ui,
                                        Pos2::new(rect.right() - 11.0, rect.center().y),
                                        glyph::CHEVRON_RIGHT,
                                        8.0,
                                        if selected { t.text } else { t.faint },
                                    );
                                    rect.right() - 22.0
                                } else {
                                    rect.right() - 8.0
                                };
                                let right = right
                                    - crate::git::badge(
                                        ui,
                                        right,
                                        rect.center().y,
                                        gs,
                                        e.is_dir,
                                        t,
                                    );
                                let right = right
                                    - crate::compare_ui::badge(
                                        ui,
                                        right,
                                        rect.center().y,
                                        cs,
                                        e.is_dir,
                                        t,
                                    );
                                let right = (right
                                    - crate::tags_ui::dots(ui, right, rect.center().y, &tagged, t))
                                .max(x + icon + 29.0);
                                name_rect =
                                    Rect::from_x_y_ranges(x + icon + 9.0..=right, rect.y_range());
                                if !renaming {
                                    elided = theme::paint_text(
                                        ui,
                                        name_rect,
                                        name,
                                        FontId::proportional(t.font - 0.5),
                                        color,
                                        false,
                                    );
                                }
                            } else {
                                let icon_rect = Rect::from_center_size(
                                    Pos2::new(rect.center().x, rect.top() + 8.0 + icon / 2.0),
                                    Vec2::splat(icon),
                                );
                                paint_icon(ui, icon_rect, e, t, icons);
                                crate::git::badge(
                                    ui,
                                    rect.left() + 22.0,
                                    rect.top() + 12.0,
                                    gs,
                                    e.is_dir,
                                    t,
                                );
                                crate::tags_ui::dots(
                                    ui,
                                    rect.right() - 6.0,
                                    rect.top() + 10.0,
                                    &tagged,
                                    t,
                                );
                                crate::compare_ui::badge(
                                    ui,
                                    rect.right() - 6.0,
                                    rect.bottom() - 12.0,
                                    cs,
                                    e.is_dir,
                                    t,
                                );
                                name_rect = Rect::from_x_y_ranges(
                                    rect.left() + 6.0..=rect.right() - 6.0,
                                    icon_rect.bottom() + 6.0..=rect.bottom() - 4.0,
                                );
                                if !renaming {
                                    elided = paint_wrapped_name(
                                        ui,
                                        name_rect,
                                        name,
                                        t.font - 1.0,
                                        color,
                                    );
                                }
                            }
                            if single && hovered && !renaming {
                                let g = theme::galley(
                                    ui,
                                    name,
                                    FontId::proportional(t.font),
                                    color,
                                    name_rect.width(),
                                );
                                if details || one_line {
                                    let y = rect.center().y + g.size().y / 2.0 - 1.0;
                                    ui.painter().hline(
                                        name_rect.left()..=name_rect.left() + g.size().x,
                                        y,
                                        Stroke::new(1.0, color),
                                    );
                                }
                            }
                            if renaming && let Some(r) = rename.as_mut() {
                                let edit_rect = if details || one_line {
                                    Rect::from_center_size(
                                        Pos2::new(name_rect.center().x, rect.center().y),
                                        Vec2::new(name_rect.width(), 26.0),
                                    )
                                } else {
                                    Rect::from_min_size(
                                        name_rect.min,
                                        Vec2::new(name_rect.width(), 26.0),
                                    )
                                };
                                let mut field = ui.new_child(UiBuilder::new().max_rect(edit_rect));
                                out.rename = crate::ops_ui::rename_field(
                                    &mut field,
                                    r,
                                    Id::unique(("rename", s)),
                                );
                            }

                            // Tooltips: folder tips setting, or the full name when truncated.
                            let resp = if hovered
                                && !renaming
                                && !e.is_dir
                                && !content_terms.is_empty()
                            {
                                let line =
                                    match self.snippets.get(ui.ctx(), &e.path, &content_terms) {
                                        None => "Reading…".to_owned(),
                                        Some(None) => {
                                            "No matching line (the match may be in metadata)."
                                                .to_owned()
                                        }
                                        Some(Some(s)) => s,
                                    };
                                resp.on_hover_text(format!("{}\n\n{line}", e.display_name))
                            } else if tips_on && hovered && !renaming {
                                if e.is_dir {
                                    out.tip = Some(e.path.clone());
                                    let tip = self.tips.get(&e.path);
                                    let text = match tip {
                                        Some(Some(t)) => t.to_owned(),
                                        _ => "Calculating size…".to_owned(),
                                    };
                                    let mut full_text = String::new();
                                    if elided {
                                        full_text.push_str(&e.display_name);
                                        full_text.push('\n');
                                    }
                                    if let Some(m) = e.modified {
                                        full_text.push_str(&format!(
                                            "Date modified: {}\n",
                                            format_time(m)
                                        ));
                                    }
                                    full_text.push_str(&text);
                                    resp.on_hover_text(full_text)
                                } else {
                                    let tip = file_tip(e);
                                    resp.on_hover_text(if elided {
                                        format!("{}\n{tip}", e.display_name)
                                    } else {
                                        tip
                                    })
                                }
                            } else if elided {
                                resp.on_hover_text(&e.display_name)
                            } else {
                                resp
                            };

                            // The whole strip left of the icon toggles, so there's no dead gap
                            // between the box and the icon in list views.
                            let box_hit = if details {
                                Rect::from_x_y_ranges(
                                    rect.left()..=rect.left() + ROW_PAD + 26.0,
                                    rect.y_range(),
                                )
                            } else if one_line {
                                Rect::from_x_y_ranges(
                                    rect.left()..=rect.left() + 30.0,
                                    rect.y_range(),
                                )
                            } else {
                                box_rect.expand(4.0)
                            };
                            let in_box = checkboxes
                                && resp
                                    .interact_pointer_pos()
                                    .is_some_and(|p| box_hit.contains(p));
                            if resp.double_clicked() && !single && !in_box {
                                out.action = Some(RowAction::Activate(pos));
                            } else if resp.middle_clicked() && e.is_dir {
                                out.action = Some(RowAction::NewTab(pos));
                            } else if resp.clicked() {
                                let m = resp.ctx.input(|i| i.modifiers);
                                out.action = Some(if in_box {
                                    RowAction::Toggle(pos)
                                } else if single && !m.command && !m.shift {
                                    RowAction::Activate(pos)
                                } else {
                                    RowAction::Click {
                                        pos,
                                        ctrl: m.command,
                                        shift: m.shift,
                                    }
                                });
                            } else if resp.secondary_clicked() {
                                out.action = Some(RowAction::Secondary(pos));
                            }
                            if resp.drag_started() && !renaming && !in_box {
                                out.drag_start = Some(pos);
                            }
                            if let Some(dragged) = dragging
                                && e.is_dir
                                && !dragged.contains(&e.path)
                            {
                                crate::dragdrop::target(ui, rect, &e.path, &mut out.drop);
                            }
                            if resp.secondary_clicked() && crate::keyhook::shift_held() {
                                out.menu = Some(Some(Cmd::ShellMenu));
                            } else {
                                resp.context_menu(|ui| {
                                    item_menu(
                                        ui,
                                        e,
                                        &mut out.menu,
                                        tags,
                                        &mut out.tag,
                                        &mut out.plugin,
                                        diff_pick,
                                    );
                                });
                            }
                        }
                    }
                }
            }
        });
        if dragging.is_some()
            && let Some(dir) = side
                .tabs
                .active()
                .pane
                .current()
                .filter(|p| !lucis_rover_core::path::is_page(p))
        {
            crate::dragdrop::target(ui, body, dir, &mut out.drop);
        }
        side.scroll = (output.state.clamped_offset().y, output.inner_rect.height());
        side.cursor_rect = out.cursor_rect;
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn header_ui(
        ui: &mut Ui,
        header: Rect,
        name_w: f32,
        cols: &mut [f32; 3],
        (show_date, show_type): (bool, bool),
        (plugin_cols, available): (&[crate::plugins_ui::ColRef], &[(String, String, bool)]),
        pane: &Pane,
        out: &mut Outcome,
        t: &Theme,
    ) {
        let painter = ui.painter();
        painter.hline(
            header.x_range(),
            header.bottom() - 0.5,
            Stroke::new(1.0, t.line),
        );
        let sort = pane.sort();
        let font = FontId::proportional(t.small());
        let mut x = header.left() + ROW_PAD;
        // (label, sort key, x, width, right-aligned, resizable column index)
        #[allow(clippy::type_complexity)]
        let mut columns: Vec<(&str, Option<SortKey>, f32, f32, bool, Option<usize>)> =
            vec![("Name", Some(SortKey::Name), x, name_w, false, None)];
        x += name_w;
        if show_date {
            columns.push((
                "Date modified",
                Some(SortKey::Modified),
                x,
                cols[0],
                false,
                Some(0),
            ));
            x += cols[0];
        }
        if show_type && pane.is_results() {
            columns.push(("Folder", Some(SortKey::Folder), x, cols[1], false, Some(1)));
            x += cols[1];
        } else if show_type {
            columns.push(("Type", Some(SortKey::Type), x, cols[1], false, Some(1)));
            x += cols[1];
        }
        for c in plugin_cols {
            columns.push((c.title.as_str(), None, x, c.width, c.right, None));
            x += c.width;
        }
        let size_w = header.right() - ROW_PAD - x;
        columns.push(("Size", Some(SortKey::Size), x, size_w, true, Some(2)));
        let mut group_out = None;
        let mut sort_out = None;
        for (label, key, cx, w, right, ci) in columns {
            let r = Rect::from_x_y_ranges(cx..=cx + w, header.y_range());
            let resp = ui.interact(r, ui.scope_id().with(("hdr", label)), Sense::click());
            crate::accessibility::set_node(
                ui,
                resp.id,
                egui::accesskit::Role::ColumnHeader,
                label,
                None,
                None,
            );
            if resp.hovered() {
                ui.painter()
                    .rect_filled(r.shrink2(Vec2::new(0.0, 4.0)), 4, t.hover);
            }
            let active = key == Some(sort.key);
            let g = theme::galley(
                ui,
                label,
                font.clone(),
                if active { t.text } else { t.muted },
                w - 24.0,
            );
            let gw = g.size().x;
            let tx = if right {
                r.right() - 7.0 - gw
            } else {
                r.left()
            };
            ui.painter()
                .galley(Pos2::new(tx, r.center().y - g.size().y / 2.0), g, t.muted);
            if active {
                let ax = if right { tx - 10.0 } else { tx + gw + 9.0 };
                theme::paint_glyph(
                    ui,
                    Pos2::new(ax, r.center().y + 1.0),
                    if sort.ascending {
                        glyph::CHEVRON_UP
                    } else {
                        glyph::CHEVRON_DOWN
                    },
                    8.0,
                    t.faint,
                );
            }
            if resp.clicked()
                && let Some(key) = key
            {
                out.sort = Some(sort.toggled(key));
            }
            resp.context_menu(|ui| {
                ui.menu_button(theme::mi("Sort by"), |ui| {
                    sort_menu(ui, sort, &mut sort_out)
                });
                ui.menu_button(theme::mi("Group by"), |ui| {
                    group_menu(ui, pane.group_by(), &mut group_out)
                });
                if !available.is_empty() {
                    ui.separator();
                    ui.label(
                        egui::RichText::new("Plugin columns")
                            .size(t.small())
                            .color(t.muted),
                    );
                    for (k, title, shown) in available {
                        let mut on = *shown;
                        if ui.checkbox(&mut on, title.as_str()).clicked() {
                            out.plugin_column = Some(k.clone());
                        }
                    }
                }
            });
            // Resize handle on the left edge of each metadata column.
            if let Some(ci) = ci {
                let handle = Rect::from_center_size(
                    Pos2::new(cx, header.center().y),
                    Vec2::new(8.0, HEADER_H),
                );
                let h = ui.interact(
                    handle,
                    ui.scope_id().with(("hdr-resize", ci)),
                    Sense::drag(),
                );
                if h.hovered() || h.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    ui.painter()
                        .vline(cx, header.y_range().shrink(8.0), Stroke::new(1.0, t.faint));
                }
                if h.dragged() {
                    cols[ci] = (cols[ci] - h.drag_delta().x).clamp(50.0, 600.0);
                }
                if h.double_clicked() {
                    cols[ci] = crate::settings::DEFAULT_COLUMNS[ci];
                }
            }
        }
        if let Some(sv) = sort_out {
            out.sort = Some(sv);
        }
        if let Some(g) = group_out {
            out.background = Some(BgAction::Group(g));
        }
    }

    fn apply_outcome(&mut self, s: usize, out: Outcome) {
        match out.rename {
            Some(RenameResult::Commit) => {
                self.commit_rename(s);
            }
            Some(RenameResult::Cancel) => self.sides[s].rename = None,
            None => {}
        }
        if !out.non_ascii.is_empty() {
            self.fonts.ensure(&self.ctx, &out.non_ascii);
        }
        if let Some(c) = out.columns {
            self.settings.columns = c;
        }
        if let Some(p) = out.tip {
            self.request_folder_tip(&p);
        }
        if let Some(sort) = out.sort {
            self.set_sort(s, sort);
        }
        if out.drop.is_some() {
            self.drop_hover = out.drop;
        }
        if let Some(pos) = out.drag_start {
            self.begin_item_drag(s, pos);
        }
        if out.action.is_some() || out.menu.is_some() || out.background.is_some() {
            self.active = s;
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
            self.active = s;
            self.apply_tag_menu(s, m);
        }
        if let Some((r, place)) = out.plugin {
            self.active = s;
            self.run_plugin(&r, place);
        }
        if let Some(key) = out.plugin_column {
            let hidden = &mut self.settings.plugin_columns_hidden;
            match hidden.iter().position(|k| *k == key) {
                Some(i) => {
                    hidden.remove(i);
                }
                None => hidden.push(key),
            }
        }
    }
}

/// Up to two centered lines for icon views; returns whether the name was shortened.
fn paint_wrapped_name(ui: &Ui, rect: Rect, name: &str, size: f32, color: egui::Color32) -> bool {
    use egui::text::{LayoutJob, TextWrapping};
    let mut job = LayoutJob::simple(
        name.to_owned(),
        FontId::proportional(size),
        color,
        rect.width(),
    );
    job.wrap = TextWrapping {
        max_width: rect.width(),
        max_rows: 2,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    job.halign = egui::Align::Center;
    let g = ui.painter().layout_job(job);
    let elided = g.elided;
    ui.painter()
        .galley(Pos2::new(rect.center().x, rect.top()), g, color);
    elided
}

/// Where a search result lives, relative to the searched folder (`.` for directly inside).
fn result_folder(base: Option<&std::path::Path>, path: &std::path::Path) -> String {
    let parent = path.parent().unwrap_or(path);
    match base.and_then(|b| parent.strip_prefix(b).ok()) {
        Some(rel) if rel.as_os_str().is_empty() => ".".into(),
        Some(rel) => rel.display().to_string(),
        None => parent.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_grouped_item_keeps_its_render_height() {
        let groups = [GroupRun {
            start: 0,
            len: 1,
            label: "Files".into(),
        }];
        let layout = Layout::new(1, &groups, 1, 36.0, 32.0);
        let rows = layout.visible(0.0, 200.0, 32.0);
        let (y, height, row) = rows[1];
        assert!(matches!(row, Row::Items(0, 1)));
        assert_eq!(height, 36.0);
        assert_eq!(layout.span_of(0), Some((y, y + height)));
        assert_eq!(layout.total(), y + height);
    }

    #[test]
    fn trailing_partial_grid_rows_match_the_scroll_span() {
        let groups = [GroupRun {
            start: 0,
            len: 5,
            label: "Files".into(),
        }];
        let layout = Layout::new(5, &groups, 3, 100.0, 32.0);
        let rows = layout.visible(120.0, 240.0, 32.0);
        let &(y, height, row) = rows
            .iter()
            .find(|(_, _, row)| matches!(row, Row::Items(3, 2)))
            .expect("last row is visible");
        assert!(matches!(row, Row::Items(3, 2)));
        assert_eq!(layout.span_of(3), Some((y, y + height)));
        assert_eq!(layout.span_of(4), Some((y, y + height)));
        assert_eq!(layout.span_of(5), None);
        assert_eq!(layout.total(), y + height);
    }
}
