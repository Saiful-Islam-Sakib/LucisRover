//! Frame-scoped resources and geometry shared by the list renderers.

use std::path::{Path, PathBuf};

use egui::{Color32, Rect};
use lucis_rover_core::{entry::Entry, pane::Pane};
use lucis_rover_ops::compare::State;

use crate::{
    features::compare::state::PaneView,
    foldersize::FolderSizes,
    git::{GitStatus, GitView},
    icons::Icons,
    jobs::Rename,
    services::{
        plugins::{ColRef, ColumnCache, Snapshot},
        snippets::Snippets,
    },
    settings::{Settings, ViewMode},
    tags::{TagDef, Tags},
    theme::Theme,
    tips::FolderTips,
};

pub(super) struct RowGeometry {
    pub details: bool,
    pub columns: bool,
    pub one_line: bool,
    pub name_w: f32,
    pub shown: Vec<super::geometry::Shown>,
    pub facts: crate::services::column_facts::Wanted,
    pub icon: f32,
}

pub(super) struct ListEnv<'a> {
    pub s: usize,
    pub tab_id: u64,
    pub pane: &'a Pane,
    pub rename: &'a mut Option<Rename>,
    pub geometry: RowGeometry,
    pub t: &'a Theme,
    pub settings: &'a Settings,
    pub icons: &'a Icons,
    pub plugin_cols: &'a [ColRef],
    pub plugins: &'a Snapshot,
    pub plugin_cache: &'a mut ColumnCache,
    pub column_facts: &'a mut crate::services::column_facts::ColumnFacts,
    pub tags: &'a Tags,
    pub diff_pick: Option<&'a Path>,
    pub folder_sizes: &'a FolderSizes,
    pub dragging: Option<&'a [PathBuf]>,
    pub git: Option<GitView<'a>>,
    pub cmp: Option<PaneView<'a>>,
    pub content_terms: &'a [String],
    pub snippets: &'a mut Snippets,
    pub tips: &'a FolderTips,
    pub any_selected: bool,
    pub cursor: Option<usize>,
    pub base: Option<&'a Path>,
}

#[derive(Clone, Copy)]
pub(super) struct ItemPaint<'a> {
    pub pos: usize,
    pub box_rect: Rect,
    pub e: &'a Entry,
    pub rect: Rect,
    pub h: f32,
    pub name: &'a str,
    pub color: Color32,
    pub renaming: bool,
    pub selected: bool,
    pub hovered: bool,
    pub gs: Option<GitStatus>,
    pub cs: Option<(State, usize)>,
    pub tagged: &'a [&'a TagDef],
}

#[derive(Clone, Copy)]
pub(super) struct NameLayout {
    pub name_rect: Rect,
    pub elided: bool,
}

pub(super) struct Background<'a> {
    pub s: usize,
    pub tab_id: u64,
    pub pane: &'a Pane,
    pub view: ViewMode,
    pub basket_n: usize,
    pub plugins: &'a Snapshot,
}
